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
//! A device with a BACnet/SC port can't claim revision 24 yet (#2852): its
//! Network Port object refuses that claim itself
//! ([`BACnetObject::check_claim`]), so a database holding one refuses it
//! however the device is linked. The server refuses it at start too, for a
//! BACnet/SC link whose port the database doesn't hold
//! ([`ProtocolRevision::check_data_link`]).

use alloc::sync::Arc;

use bacnet_types::error::Error;
use bacnet_types::protocol_revision::{ProtocolRevision, RevisionError};

use bacnet_types::enums::{ObjectType, PropertyIdentifier};

use super::ObjectDatabase;
use crate::device::DeviceObject;
use crate::property_metadata::check_revision;
use crate::traits::{BACnetObject, ClaimToken};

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
    /// refusal leaves the database, and every object in it, as it was.
    /// While it holds a Network Port that reads as a BACnet/SC port, the
    /// database refuses 24 and later itself
    /// ([`RevisionError::SecureConnectPort`], #2852), whatever that port's
    /// own [`check_claim`](BACnetObject::check_claim) answers. The ports
    /// are judged before any object is told the claim, so that refusal, or
    /// a port's read that panics, leaves every object at the claim it
    /// held; each port's Network_Type is read as it is judged. A port whose
    /// read panics only once it is told the new claim still panics after
    /// the other objects were told it.
    ///
    /// Every object is told `revision` first
    /// ([`BACnetObject::tell_claim`], which a wrapper forwards), then
    /// judged, so each is judged by what it has at `revision`: a Schedule
    /// lists Write_Every_Scheduled_Action at 24 and not at 22 while it is
    /// FALSE. On a refusal every object is told the claim again. Each held
    /// it before, unchanged since, so none refuses it unless its
    /// [`tell_claim`](BACnetObject::tell_claim) goes back on an answer it
    /// gave; such an object is logged with std and left at the claim it
    /// was told last, while the database and every other object go back.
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
        for oid in self.find_by_type(ObjectType::NETWORK_PORT) {
            if let Some(port) = self.objects.get(&oid) {
                super::sc_port::check_sc_port_fits(revision, port)?;
            }
        }
        let token = ClaimToken::new();
        let mut refused = None;
        self.objects.for_each_mut(|_, object| {
            if let Err(error) = object.tell_claim(revision, &token) {
                refused.get_or_insert(Error::from(error));
            }
        });
        if refused.is_none() {
            refused = self
                .objects
                .values()
                .find_map(|object| check_fits(revision, object).err());
        }
        if let Some(error) = refused {
            let claimed = self.protocol_revision;
            self.objects.for_each_mut(|oid, object| {
                if let Err(kept) = object.tell_claim(claimed, &token) {
                    log_warn!(
                        object = %oid,
                        error = %kept,
                        "an object refused its claim back; it keeps the one it was told last"
                    );
                }
            });
            return Err(error);
        }
        self.protocol_revision = revision;
        Ok(())
    }

    /// Tell `object` the claim, as it comes in: judged at the claim it was
    /// told before ([`check_claim`](Self::check_claim)).
    pub(super) fn tell_claim(&self, object: &mut dyn BACnetObject) -> Result<(), Error> {
        Ok(object.tell_claim(self.protocol_revision, &ClaimToken::new())?)
    }

    /// Why the claim keeps `object` out, if it does: its type or one of its
    /// rows is newer than the claim, it serves a value newer than it, or it
    /// is a [`DeviceObject`] built for another claim.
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

/// Refuse `object` for a database claiming `claimed`, judged as it stands,
/// at the claim it was told last, or because it would refuse `claimed`
/// ([`BACnetObject::check_claim`]).
pub(super) fn check_fits(
    claimed: ProtocolRevision,
    object: &(dyn BACnetObject + 'static),
) -> Result<(), Error> {
    let object_type = object.object_identifier().object_type();
    check_revision(claimed, object_type, &object.property_metadata())?;
    object.check_claim(claimed)?;
    super::sc_port::check_sc_port_fits(claimed, object)?;
    // Read through the trait, so a wrapped Channel is judged by what it
    // serves as one held as such is.
    if object_type == ObjectType::CHANNEL
        && claimed < ProtocolRevision::R24
        && object
            .read_property(PropertyIdentifier::PRESENT_VALUE, None)
            .is_ok_and(|value| crate::channel::colour_choice(&value))
    {
        return Err(RevisionError::ChannelValue {
            object: object.object_identifier(),
            claimed,
            needs: ProtocolRevision::R24,
        }
        .into());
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
    Ok(object.tell_claim(claimed, &ClaimToken::new())?)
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

#[cfg(test)]
#[path = "revision_told_tests.rs"]
mod told_tests;

#[cfg(test)]
#[path = "revision_claimant_tests.rs"]
mod claimant_tests;
