//! The Protocol_Revision a database's device claims, and the objects the
//! claim keeps out (#2846).
//!
//! A device may hold nothing a later revision than its claim introduced
//! (Clause 23 lists the few things it may take from one, and object types
//! and properties are not on it). The database is where objects arrive, so
//! it holds the claim and refuses there: an object type newer than the
//! claim, and an object whose metadata has a row of a property newer than
//! it ([`ProtocolRevision::introducing_property`]).
//! Each refusal is an [`Error::Revision`] that names the revision to claim;
//! nothing is hidden from the wire instead.
//!
//! The claim has one owner, the [`DeviceIdentity`](crate::DeviceIdentity).
//! A database is made with it ([`ObjectDatabase::with_protocol_revision`],
//! or [`DeviceIdentity::build_database`](crate::DeviceIdentity::build_database),
//! which passes its own) and no object changes it: a [`DeviceObject`] built
//! from an identity of another claim is refused like anything else that
//! doesn't fit. [`ObjectDatabase::protocol_revision`] lists the places the
//! claim is set. An application's own Device type is not seen as one here:
//! what it states as Protocol_Revision is its own to keep in step, and a
//! server refuses to start on one that differs from its identity.
//!
//! One limit is not the database's to see: a device on a BACnet/SC link
//! can't claim revision 24 yet (#2852). The declared port of such a device
//! has the same Network_Type as a loopback's, so the server refuses that
//! claim at start, where the link is known
//! ([`ProtocolRevision::check_data_link`]).

use alloc::sync::Arc;

use bacnet_types::error::Error;
use bacnet_types::protocol_revision::{ProtocolRevision, RevisionError};

use super::ObjectDatabase;
use crate::device::DeviceObject;
use crate::property_metadata::check_revision;
use crate::schedule::ScheduleObject;
use crate::traits::BACnetObject;

impl ObjectDatabase {
    /// The Protocol_Revision this database's device claims: 22, or what
    /// [`with_protocol_revision`](Self::with_protocol_revision) or
    /// [`set_protocol_revision`](Self::set_protocol_revision) gave it.
    ///
    /// # Where the claim is set
    ///
    /// In two places, both explicit, and nowhere else:
    ///
    /// 1. [`with_protocol_revision`](Self::with_protocol_revision) sets it
    ///    as the database is made. [`new`](Self::new) claims 22.
    /// 2. [`set_protocol_revision`](Self::set_protocol_revision) changes it
    ///    on a database that no server or endpoint is serving, to a
    ///    revision every object held fits.
    ///
    /// No object moves it. A [`DeviceObject`] states the claim of the
    /// identity it was built from, so [`add`](Self::add) refuses one whose
    /// claim is not the database's, whether it is the first Device, a
    /// second, or a replacement. And while a server or an endpoint serves
    /// this database ([`is_served`](Self::is_served)) the claim is fixed:
    /// the Device it serves states the identity's claim, which the start
    /// checked against this one.
    pub fn protocol_revision(&self) -> ProtocolRevision {
        self.protocol_revision
    }

    /// Whether a server or an endpoint serves this database now, until the
    /// end of its stop or its drop. The mark starts before the start ends
    /// (#2882): a server takes it once no refusal is left that would hand
    /// the database back, and an endpoint earlier, at its start's
    /// preflight, as it binds the database to its identity's Device. So a
    /// task sharing an endpoint's database can see it served, and
    /// [`set_protocol_revision`](Self::set_protocol_revision) refused, in a
    /// start that then fails; the failed start lets go of the mark. A
    /// database a refused start hands back is not served, nor is one whose
    /// server or endpoint has stopped.
    pub fn is_served(&self) -> bool {
        Arc::strong_count(&self.serving) > 1
    }

    /// Mark the database as served for as long as the returned value
    /// lives. The server takes one once its start can no longer be
    /// refused, the endpoint at its preflight's bind (a preflight that
    /// fails or is cancelled lets go of it), and both let go as they stop;
    /// nothing else should.
    #[doc(hidden)]
    pub fn serve_internal(&self) -> ServingInternal {
        ServingInternal(Arc::clone(&self.serving))
    }

    /// Change the claim to `revision`, when every object held fits it and
    /// nothing is serving the database. Raising it fits everything but a
    /// [`DeviceObject`]; lowering it is refused by the first object newer
    /// than `revision`, and by a Channel holding a colour value below 24
    /// ([`RevisionError::ChannelValue`], which names it). Either way a
    /// refusal leaves the database as it was.
    ///
    /// A [`DeviceObject`] states its identity's revision, fixed when it was
    /// built, so a database holding one of another claim is refused: remove
    /// it, set the claim, and add a Device built for `revision`.
    ///
    /// While a server or an endpoint serves the database
    /// ([`is_served`](Self::is_served)) every call is refused with
    /// [`RevisionError::Serving`], the one to the claim it already has
    /// included: a running device does not change what it claims. A
    /// database a refused start handed back, or one whose server has
    /// stopped, takes the change again.
    pub fn set_protocol_revision(&mut self, revision: ProtocolRevision) -> Result<(), Error> {
        if self.is_served() {
            return Err(RevisionError::Serving {
                claimed: self.protocol_revision,
            }
            .into());
        }
        for object in self.objects.values() {
            check_fits(revision, object)?;
        }
        self.protocol_revision = revision;
        self.objects
            .for_each_mut(|_, object| tell_claim(revision, object.as_mut()));
        Ok(())
    }

    /// Tell `object` the claim, as it comes in.
    pub(super) fn tell_claim(&self, object: &mut (dyn BACnetObject + 'static)) {
        tell_claim(self.protocol_revision, object);
    }

    /// Why the claim keeps `object` out, if it does: its type or one of its
    /// rows is newer than the claim, or it is a [`DeviceObject`] built for
    /// another claim.
    pub(super) fn check_claim(&self, object: &(dyn BACnetObject + 'static)) -> Result<(), Error> {
        check_fits(self.protocol_revision, object)
    }
}

/// What a server or an endpoint holds while it serves a database
/// ([`ObjectDatabase::serve_internal`]): the database counts as served
/// until the last of them is dropped, wherever that happens, a drop of the
/// server without a stop included.
#[doc(hidden)]
#[derive(Debug)]
pub struct ServingInternal(#[allow(dead_code, reason = "held, never read")] Arc<()>);

/// Refuse `object` for a database claiming `claimed`.
pub(super) fn check_fits(
    claimed: ProtocolRevision,
    object: &(dyn BACnetObject + 'static),
) -> Result<(), Error> {
    let stored = object.as_stored_any(crate::traits::ObjectStorageAccess(()));
    match stored.downcast_ref::<ScheduleObject>() {
        // Its Write_Every_Scheduled_Action row follows the claim it is
        // told (#2853), so it is judged by the rows it would have at
        // `claimed`, not by those of the claim it was told last.
        Some(schedule) => schedule.check_claim(claimed)?,
        None => check_revision(
            claimed,
            object.object_identifier().object_type(),
            &object.property_metadata(),
        )?,
    }
    if let Some(channel) = stored.downcast_ref::<crate::channel::ChannelObject>() {
        channel.check_claim(claimed)?;
    }
    match stock_claim(object) {
        Some(stated) if stated != claimed => Err(RevisionError::Mismatch {
            device: u64::from(stated.get()),
            claimed,
        }
        .into()),
        _ => Ok(()),
    }
}

/// What [`ObjectDatabase::with_object_adapter`] left in a slot, held to the
/// claim as an added object is, and told it.
pub(super) fn check_adapted(
    claimed: ProtocolRevision,
    object: &mut (dyn BACnetObject + 'static),
) -> Result<(), Error> {
    check_fits(claimed, object)?;
    tell_claim(claimed, object);
    Ok(())
}

/// Give `object` the claim when what it takes or serves depends on it: a
/// Channel, whose value has choices newer than revision 22, and a
/// Schedule, which has Write_Every_Scheduled_Action from 24 (#2853).
fn tell_claim(claimed: ProtocolRevision, object: &mut (dyn BACnetObject + 'static)) {
    let stored = object.as_stored_any_mut(crate::traits::ObjectStorageAccess(()));
    // Checked before every call ([`check_fits`]).
    let told = if let Some(channel) = stored.downcast_mut::<crate::channel::ChannelObject>() {
        channel.set_protocol_revision(claimed)
    } else if let Some(schedule) = stored.downcast_mut::<ScheduleObject>() {
        schedule.set_protocol_revision(claimed)
    } else {
        Ok(())
    };
    debug_assert!(told.is_ok());
}

/// The claim `object` states, when it is the bundled Device itself and not
/// an application's own type or a wrapper around one. Only ever compared
/// with the database's claim, never taken from here.
fn stock_claim(object: &(dyn BACnetObject + 'static)) -> Option<ProtocolRevision> {
    object
        .as_stored_any(crate::traits::ObjectStorageAccess(()))
        .downcast_ref::<DeviceObject>()
        .map(DeviceObject::protocol_revision)
}

#[cfg(test)]
#[path = "revision_tests.rs"]
mod tests;
