//! Write_Every_Scheduled_Action, the Boolean that Addendum 135-2020bv gives
//! the Schedule at revision 24 (#2853), and the claimed Protocol_Revision
//! that decides whether a Schedule has it.
//!
//! The addendum's new subclause of 12.24 has the property choose between
//! two rules for writing the references. TRUE: each time-value, or
//! Schedule_Default, that comes into effect is written, whether or not
//! Present_Value changes, and one that a change of the Device's clock
//! brings into effect counts as well. FALSE, or no such property: the
//! 135-2020 rule, a write only when the calculated value changes or the
//! last one is unknown, as after a restart. What one scheduled action is
//! here is [`ScheduledAction`](super::evaluation::ScheduledAction).
//!
//! The addendum leaves these to the implementation:
//!
//! - The default. It names none; a Schedule starts FALSE, which is how a
//!   Schedule without the property behaves.
//! - A NULL time-value. Under TRUE it is an action like any other time-value
//!   that comes into effect: one that hands control to Schedule_Default
//!   writes Schedule_Default even when that was in effect already, so two
//!   NULLs in a day write it twice, and an exception's NULL that hands
//!   control back to a weekly entry already in effect writes that entry's
//!   value again, so an exception made only of NULLs rewrites it at each of
//!   its entries (lead decisions for #2853, the strict reading). FALSE
//!   writes only a change, as before.
//! - Writability. Table 12-28 marks the row O, with no W, and the
//!   conformance rules at the start of Clause 12 leave it to each
//!   implementation whether such a property takes writes. Here it does,
//!   as the Schedule's other configuration does.
//! - A failed write. Nothing is retried for this property: under TRUE the
//!   next action writes every reference again. Clause 12.24.4 still has a
//!   failed member leave the others written, and the retry of a datatype
//!   or reference refusal (#1436) works as before under either setting.
//!
//! A device claiming less than 24 has no such property (#2846). The
//! Schedule's row, and so a read or write of it, follows the claim it is
//! told ([`BACnetObject::tell_claim`](crate::traits::BACnetObject::tell_claim)).
//! Set TRUE, it has the row whatever it was told, so a database claiming
//! less refuses it when it is added, naming 24.

use bacnet_types::enums::ObjectType;
use bacnet_types::error::Error;
use bacnet_types::primitives::PropertyValue;
use bacnet_types::protocol_revision::{ProtocolRevision, RevisionError};

use super::{ScheduleObject, metadata};
use crate::common;
use crate::property_metadata::check_revision;

impl ScheduleObject {
    /// The claimed Protocol_Revision of the device this Schedule is in: 22
    /// until an [`ObjectDatabase`](crate::database::ObjectDatabase) takes
    /// the Schedule, then that database's claim, kept in step with it.
    ///
    /// From 24 the Schedule has Write_Every_Scheduled_Action (Addendum
    /// 135-2020bv). Below it a read or write of the property is
    /// UNKNOWN_PROPERTY, unless
    /// [`set_write_every_scheduled_action`](Self::set_write_every_scheduled_action)
    /// set it TRUE, which only a claim of 24 holds.
    pub fn protocol_revision(&self) -> ProtocolRevision {
        self.claimed
    }

    /// The answer to [`BACnetObject::check_claim`]: refused below 24 while
    /// Write_Every_Scheduled_Action is TRUE ([`RevisionError::Property`],
    /// which names 24).
    ///
    /// [`BACnetObject::check_claim`]: crate::traits::BACnetObject::check_claim
    pub(super) fn claim_fits(&self, claimed: ProtocolRevision) -> Result<(), RevisionError> {
        check_revision(
            claimed,
            ObjectType::SCHEDULE,
            metadata::rows(self.has_write_every_at(claimed)),
        )
    }

    /// Take the claim for [`BACnetObject::tell_claim`]: what
    /// [`claim_fits`](Self::claim_fits) refuses leaves the claim as it was.
    ///
    /// [`BACnetObject::tell_claim`]: crate::traits::BACnetObject::tell_claim
    pub(super) fn take_claim(&mut self, claimed: ProtocolRevision) -> Result<(), RevisionError> {
        self.claim_fits(claimed)?;
        self.claimed = claimed;
        Ok(())
    }

    /// Write_Every_Scheduled_Action: whether every scheduled action writes
    /// the references, not only one that changes the value. FALSE unless
    /// set.
    pub fn write_every_scheduled_action(&self) -> bool {
        self.write_every_scheduled_action
    }

    /// Set Write_Every_Scheduled_Action.
    ///
    /// TRUE is revision 24's (Addendum 135-2020bv): the Schedule then has
    /// the property whatever claim it was told, so a database claiming less
    /// refuses it when added, and a claim below 24 is refused while it
    /// holds ([`BACnetObject::tell_claim`](crate::traits::BACnetObject::tell_claim)).
    /// FALSE is the rule of a Schedule without the property, so below 24
    /// it changes nothing.
    pub fn set_write_every_scheduled_action(&mut self, every: bool) {
        self.write_every_scheduled_action = every;
    }

    /// Whether the Schedule has the property at `claimed`.
    pub(super) fn has_write_every_at(&self, claimed: ProtocolRevision) -> bool {
        self.write_every_scheduled_action || claimed >= ProtocolRevision::R24
    }

    /// The property's value, while the Schedule has it.
    pub(super) fn read_write_every(&self) -> Option<PropertyValue> {
        self.has_write_every_at(self.claimed)
            .then_some(PropertyValue::Boolean(self.write_every_scheduled_action))
    }

    /// WriteProperty of Write_Every_Scheduled_Action, or `None` while the
    /// Schedule has no such property.
    pub(super) fn write_write_every(&mut self, value: &PropertyValue) -> Option<Result<(), Error>> {
        if !self.has_write_every_at(self.claimed) {
            return None;
        }
        Some(match value {
            PropertyValue::Boolean(every) => {
                self.write_every_scheduled_action = *every;
                Ok(())
            }
            _ => Err(common::invalid_data_type_error()),
        })
    }
}
