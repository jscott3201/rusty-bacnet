//! The Protocol_Revision a database's device claims, and the objects the
//! claim keeps out (#2846).
//!
//! A device may hold nothing a later revision than its claim introduced
//! (Clause 23 lists the few things it may take from one, and object types
//! and properties are not on it). The database is where objects arrive, so
//! it holds the claim and refuses there: an object type newer than the
//! claim, and an object whose metadata has a row newer than it
//! ([`PropertyMetadata::revision`](crate::property_metadata::PropertyMetadata::revision)).
//! Each refusal is an [`Error::Revision`] that names the revision to claim;
//! nothing is hidden from the wire instead.
//!
//! The claim is set in one place, the
//! [`DeviceIdentity`](crate::DeviceIdentity), and reaches the database with
//! the [`DeviceObject`] built from it: a database takes that Device's claim
//! when the Device is added. A database with no such Device claims 22, or
//! what [`ObjectDatabase::with_protocol_revision`] gave it, so add the
//! Device first. An application's own Device type brings no claim: what it
//! states as Protocol_Revision is its own to keep in step, and a server
//! refuses to start on one that differs from its identity.
//!
//! [`ObjectDatabase::protocol_revision`] lists every place the claim moves.
//!
//! One limit is not the database's to see: a device on a BACnet/SC link
//! can't claim revision 24 yet (#2852). The declared port of such a device
//! has the same Network_Type as a loopback's, so the server refuses that
//! claim at start, where the link is known.

use bacnet_types::enums::ObjectType;
use bacnet_types::error::Error;
use bacnet_types::protocol_revision::{ProtocolRevision, RevisionError};

use super::ObjectDatabase;
use crate::device::DeviceObject;
use crate::property_metadata::check_revision;
use crate::traits::BACnetObject;

impl ObjectDatabase {
    /// The Protocol_Revision this database's device claims: what its
    /// [`DeviceObject`] brought when it was added, or else 22 or what
    /// [`with_protocol_revision`](Self::with_protocol_revision) gave it.
    ///
    /// # When the claim moves
    ///
    /// The claim changes in three places and nowhere else:
    ///
    /// 1. [`with_protocol_revision`](Self::with_protocol_revision) sets it
    ///    as the database is made, before it holds anything.
    /// 2. [`set_protocol_revision`](Self::set_protocol_revision) changes it
    ///    on a database that holds no [`DeviceObject`] of another claim, and
    ///    only to a revision every held object fits.
    /// 3. [`add`](Self::add) of a [`DeviceObject`] whose identity claims
    ///    something else, when the database then holds no other Device: it
    ///    is the first Device in, or it replaces the only one under the same
    ///    identifier. Every other object held is checked against the new
    ///    claim first, so the claim never moves below an object already in:
    ///    the first one that doesn't fit refuses the add, and the database,
    ///    its Device and its claim stay as they were.
    ///
    /// Nothing else moves it. Adding any other object, removing an object
    /// (the Device included: the claim it brought stays) and a write to a
    /// property leave it alone. So does a [`DeviceObject`] added beside
    /// another Device, which is refused when the two claims differ, and an
    /// application's own Device type or a wrapper around a [`DeviceObject`],
    /// neither of which is seen as one here.
    pub fn protocol_revision(&self) -> ProtocolRevision {
        self.protocol_revision
    }

    /// Change the claim of a database that holds no [`DeviceObject`] to
    /// `revision`, when every object held fits it. Raising it always does;
    /// lowering it is refused, with the database unchanged, by the first
    /// object newer than `revision`.
    ///
    /// A [`DeviceObject`] states its identity's revision, fixed when it was
    /// built, so a database holding one of another claim is refused too:
    /// add a Device built for `revision` in its place, which brings the
    /// claim with it.
    pub fn set_protocol_revision(&mut self, revision: ProtocolRevision) -> Result<(), Error> {
        for object in self.objects.values() {
            check_revision(
                revision,
                object.object_identifier().object_type(),
                &object.property_metadata(),
            )?;
            if let Some(device) = stock_claim(object.as_ref())
                && device != revision
            {
                return Err(RevisionError::Mismatch {
                    device: u64::from(device.get()),
                    claimed: revision,
                }
                .into());
            }
        }
        self.protocol_revision = revision;
        Ok(())
    }

    /// The claim once `object` is in, or why the claim keeps it out.
    ///
    /// Any object but a [`DeviceObject`] has to fit the claim as it stands.
    /// A [`DeviceObject`] brings its own: the first one in, or one
    /// replacing the only Device, moves the claim to its identity's, when
    /// every object already held fits that. Beside another Device it has to
    /// claim what the database does.
    /// [`protocol_revision`](Self::protocol_revision) lists every place the
    /// claim moves.
    pub(super) fn claim_with(
        &self,
        object: &(dyn BACnetObject + 'static),
    ) -> Result<ProtocolRevision, Error> {
        let claimed = self.protocol_revision;
        let oid = object.object_identifier();
        let rows = object.property_metadata();
        let Some(stated) = stock_claim(object) else {
            check_revision(claimed, oid.object_type(), &rows)?;
            return Ok(claimed);
        };
        if stated != claimed {
            let beside_another = self
                .type_index
                .get(&ObjectType::DEVICE)
                .is_some_and(|devices| devices.iter().any(|held| *held != oid));
            if beside_another {
                return Err(RevisionError::Mismatch {
                    device: u64::from(stated.get()),
                    claimed,
                }
                .into());
            }
            for (held, other) in &self.objects {
                if *held != oid {
                    check_revision(stated, held.object_type(), &other.property_metadata())?;
                }
            }
        }
        check_revision(stated, oid.object_type(), &rows)?;
        Ok(stated)
    }
}

/// The claim `object` brings, when it is the bundled Device itself and not
/// an application's own type or a wrapper around one.
fn stock_claim(object: &(dyn BACnetObject + 'static)) -> Option<ProtocolRevision> {
    object
        .as_stored_any(crate::traits::ObjectStorageAccess(()))
        .downcast_ref::<DeviceObject>()
        .map(DeviceObject::protocol_revision)
}

#[cfg(test)]
#[path = "revision_tests.rs"]
mod tests;
