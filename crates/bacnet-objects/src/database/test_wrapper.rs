//! Test wrappers an application might put round an object through the
//! adapter hook (#2882). Each lends the object it wraps and passes on the
//! capabilities an object leaving the database is ended through (timed,
//! the Event Enrollment evaluation, the Schedule runner) and a Device's
//! authority (#2852).
//!
//! - [`NewerRow`] adds a row of a property revision 24 introduced, so the
//!   hook refuses it on a device claiming less.
//! - [`Plain`] adds nothing and forwards the claim it is told.
//! - [`Plain::deaf`] adds nothing and keeps the claim from the object
//!   inside, forwarding neither [`BACnetObject::tell_claim`] nor
//!   [`BACnetObject::check_claim`].

use alloc::borrow::Cow;
use alloc::boxed::Box;

use bacnet_types::enums::PropertyIdentifier;
use bacnet_types::error::Error;
use bacnet_types::primitives::{ObjectIdentifier, PropertyValue};
use bacnet_types::protocol_revision::{ProtocolRevision, RevisionError};

use crate::property_metadata::{PropertyConformance, PropertyMetadata, PropertyWriteCapability};
use crate::traits::{
    BACnetObject, ClaimToken, EnrollmentEval, ObjectStorageAccess, ScheduleRunner, Timed,
};

/// The wrapper that adds a newer row.
pub(crate) type NewerRow = Wrapper<true>;

/// The wrapper that adds nothing.
pub(crate) type Plain = Wrapper<false>;

/// A wrapper; `None` only for the moment [`wrap`](Self::wrap) swaps.
pub(crate) struct Wrapper<const NEWER_ROW: bool> {
    inner: Option<Box<dyn BACnetObject>>,
    forwards_claim: bool,
}

impl<const NEWER_ROW: bool> Wrapper<NEWER_ROW> {
    /// Wrap what `slot` holds: a `with_object_adapter` callback.
    pub(crate) fn wrap(slot: &mut Box<dyn BACnetObject>) {
        Self::swap_in(slot, true);
    }

    fn swap_in(slot: &mut Box<dyn BACnetObject>, forwards_claim: bool) {
        let placeholder: Box<dyn BACnetObject> = Box::new(Self {
            inner: None,
            forwards_claim,
        });
        let original = core::mem::replace(slot, placeholder);
        *slot = Box::new(Self {
            inner: Some(original),
            forwards_claim,
        });
    }

    /// The object `wrapper`, one of these, wraps.
    pub(crate) fn unwrap(mut wrapper: Box<dyn BACnetObject>) -> Box<dyn BACnetObject> {
        let wrapper: &mut Self = wrapper
            .as_stored_any_mut(ObjectStorageAccess(()))
            .downcast_mut()
            .expect("this wrapper");
        wrapper.inner.take().expect("wrapped")
    }

    fn inner(&self) -> &dyn BACnetObject {
        self.inner.as_deref().expect("wrapped")
    }

    fn inner_mut(&mut self) -> &mut Box<dyn BACnetObject> {
        self.inner.as_mut().expect("wrapped")
    }
}

impl Plain {
    /// Wrap what `slot` holds without forwarding the claim.
    pub(crate) fn deaf(slot: &mut Box<dyn BACnetObject>) {
        Self::swap_in(slot, false);
    }
}

impl<const NEWER_ROW: bool> BACnetObject for Wrapper<NEWER_ROW> {
    fn object_identifier(&self) -> ObjectIdentifier {
        self.inner().object_identifier()
    }

    fn object_name(&self) -> &str {
        self.inner().object_name()
    }

    fn read_property(
        &self,
        property: PropertyIdentifier,
        index: Option<u32>,
    ) -> Result<PropertyValue, Error> {
        self.inner().read_property(property, index)
    }

    fn write_property(
        &mut self,
        property: PropertyIdentifier,
        index: Option<u32>,
        value: PropertyValue,
        priority: Option<u8>,
    ) -> Result<(), Error> {
        self.inner_mut()
            .write_property(property, index, value, priority)
    }

    fn property_metadata(&self) -> Cow<'_, [PropertyMetadata]> {
        let rows = self.inner().property_metadata();
        if !NEWER_ROW {
            return rows;
        }
        let mut rows = rows.into_owned();
        rows.push(PropertyMetadata::new(
            PropertyIdentifier::HIGH_END_TRIM,
            PropertyConformance::Optional,
            None,
            PropertyWriteCapability::ReadOnly,
        ));
        Cow::Owned(rows)
    }

    fn check_claim(&self, claimed: ProtocolRevision) -> Result<(), RevisionError> {
        if !self.forwards_claim {
            return Ok(());
        }
        self.inner().check_claim(claimed)
    }

    fn tell_claim(
        &mut self,
        claimed: ProtocolRevision,
        token: &ClaimToken,
    ) -> Result<(), RevisionError> {
        if !self.forwards_claim {
            return Ok(());
        }
        self.inner_mut().tell_claim(claimed, token)
    }

    fn timed(&mut self) -> Option<&mut dyn Timed> {
        self.inner_mut().timed()
    }

    fn device_authority_internal(&mut self) -> Option<crate::device::DeviceAuthority<'_>> {
        self.inner_mut().device_authority_internal()
    }

    fn enrollment_eval(&self) -> Option<&dyn EnrollmentEval> {
        self.inner().enrollment_eval()
    }

    fn enrollment_eval_mut(&mut self) -> Option<&mut dyn EnrollmentEval> {
        self.inner_mut().enrollment_eval_mut()
    }

    fn schedule_runner(&mut self) -> Option<&mut dyn ScheduleRunner> {
        self.inner_mut().schedule_runner()
    }
}
