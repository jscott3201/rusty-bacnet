//! The adapter hook, [`ObjectDatabase::with_object_adapter`], and what it
//! does with an object the claimed Protocol_Revision refuses (#2846).

use crate::prelude::*;
use bacnet_types::error::Error;
use bacnet_types::error::Lifecycle;
use bacnet_types::primitives::ObjectIdentifier;
use bacnet_types::protocol_revision::ProtocolRevision;

use super::{ObjectDatabase, revision};
use crate::traits::BACnetObject;

/// Whether a database claiming `claimed` would keep `object`: everything
/// [`ObjectDatabase::with_object_adapter`] judges in what its callback
/// leaves (#2846). That is the object's type and each of its rows against
/// the claim ([`check_revision`](crate::property_metadata::check_revision)),
/// whether it would take `claimed` ([`BACnetObject::check_claim`]), and
/// three things rows don't show: a Channel, wrapped or not, serving a colour
/// value as Present_Value below revision 24, a bare
/// [`DeviceObject`](crate::device::DeviceObject) built for another claim,
/// and a Network Port, wrapped or not, that reads as a BACnet/SC port at 24
/// or later (#2852).
/// The object is judged as it stands, at the claim it was told last
/// ([`BACnetObject::tell_claim`]); the hook then tells it `claimed`.
///
/// A callback calls this on the object it is about to leave, with the
/// database's [`protocol_revision`](ObjectDatabase::protocol_revision)
/// read before the call, and swaps only when it passes.
pub fn check_claim(
    claimed: ProtocolRevision,
    object: &(dyn BACnetObject + 'static),
) -> Result<(), Error> {
    revision::check_fits(claimed, object)
}

/// Why [`ObjectDatabase::with_object_adapter`] refused, and the object a
/// refusal took out of the database (#2846).
///
/// The object was taken out quietly: it still holds what it held. A
/// Schedule or Staging object keeps its slots on its targets, and a Load
/// Control its request, with its application not told to stop. So there
/// are two right things to do with [`object`](Self::object), and dropping
/// it is neither, since it leaves that commanded state behind for good:
///
/// - put the original back: unwrap it and [`add`](ObjectDatabase::add)
///   it, and the device is as it was;
/// - retire it, when the wrapper can't give the original back:
///   [`ObjectDatabase::retire_refused`] ends it as
///   [`remove`](ObjectDatabase::remove) ends an object.
///
/// It does not convert into [`Error`], so in a function returning
/// `Result<_, Error>` (or another error type with no `From` for it) a bare
/// `?` does not compile and the object can't be dropped unseen. It does
/// implement [`core::error::Error`] and is `Send + Sync`, so a bare `?`
/// into `Box<dyn core::error::Error>` (with or without `Send + Sync`), or
/// into an `anyhow::Error`, does compile and drops the object with
/// whatever it still commands. Handle it before such a `?`:
/// `.map_err(|refused| db.retire_refused(refused).0)?`.
#[must_use = "holds the object taken out of the database: add the original back or retire it"]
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
    /// claim, a [`DeviceObject`](crate::device::DeviceObject) of another
    /// claim, or a BACnet/SC Network Port at 24 or later (#2852), are
    /// refused with [`Error::Revision`] in place of the callback's result.
    /// An accepted adaptation, and a refused one, tells the Device whether
    /// the database still holds a BACnet/SC port, as an add or a removal
    /// does. Check first, inside the callback, and the swap
    /// never happens: [`check_claim`]`(claim, &wrapper)` judges exactly
    /// what the hook judges, with the database's
    /// [`protocol_revision`](Self::protocol_revision) read before the call.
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
    /// first needs none. A caller that can't put the original back retires
    /// the refused object with [`retire_refused`](Self::retire_refused).
    /// Dropping it does neither, and leaves what it commanded in place.
    ///
    /// # The Device of a served database
    ///
    /// While a server or an endpoint serves the database
    /// ([`is_served`](Self::is_served)), the slot of its
    /// [`local_device`](Self::local_device) is closed: the call is refused
    /// before the callback, as a state error
    /// ([`Lifecycle::AlreadyStarted`]), since a refusal after it would take
    /// the Device out of a running device. Adapt it before the start.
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
        if self.is_served() && self.local_device().identifier() == Some(*oid) {
            return Err(served_device().into());
        }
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
        // The slot may hold a BACnet/SC port now, or no longer (#2852).
        self.sc_port_membership_changed(*oid);
        Ok(Some(adapted))
    }

    /// End an object the adapter hook refused and took out, for a caller
    /// that can't put the original back (#2846): everything
    /// [`remove`](Self::remove) does to an object as it leaves, which the
    /// quiet take-out left undone, through the same code (#2882). The NULLs
    /// a Schedule or Staging object owes the slots it holds are queued for
    /// the server, a timed object retires as
    /// [`Retirement::Removed`](crate::traits::Retirement::Removed) (a
    /// Load Control ends its request, tells its application to stop and
    /// saves the request as ended), an Audit Reporter's status is told, an
    /// Event Enrollment's evaluator state is reset (a reset that fails is
    /// recorded, as `remove` records it), and the enrollments that
    /// monitored the object have theirs marked for a reset. What the
    /// database keeps under the identifier is left alone when another
    /// object has been added there since. Database_Revision, which the
    /// take-out moved, doesn't move again.
    ///
    /// Returns the refusal and the retired object, as `remove` hands one
    /// back; both are `None`-safe: a refusal that took nothing out retires
    /// nothing.
    pub fn retire_refused(
        &mut self,
        refused: AdapterRefused,
    ) -> (Error, Option<Box<dyn BACnetObject>>) {
        let AdapterRefused { error, object } = refused;
        let Some(mut object) = object else {
            return (error, None);
        };
        self.end_removed(object.object_identifier(), object.as_mut());
        (error, Some(object))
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
        self.sc_port_membership_changed(*oid);
        Some(object)
    }
}

/// The refusal of an adapter for the Device a running device serves.
#[cold]
fn served_device() -> Error {
    Error::state(
        Lifecycle::AlreadyStarted,
        "the Device of a served database takes no adapter",
    )
}

#[cfg(test)]
#[path = "adapter_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "adapter_retire_tests.rs"]
mod retire_tests;
