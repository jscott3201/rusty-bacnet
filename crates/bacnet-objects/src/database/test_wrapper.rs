//! A test wrapper the adapter hook refuses on a device claiming less than
//! 24 (#2882): it lends the object it wraps, adding a row of a property
//! revision 24 introduced, and passes on the capabilities an object
//! leaving the database is ended through (timed, the Event Enrollment
//! evaluation, the Schedule runner).

use alloc::borrow::Cow;
use alloc::boxed::Box;

use bacnet_types::enums::PropertyIdentifier;
use bacnet_types::error::Error;
use bacnet_types::primitives::{ObjectIdentifier, PropertyValue};

use crate::property_metadata::{PropertyConformance, PropertyMetadata, PropertyWriteCapability};
use crate::traits::{BACnetObject, EnrollmentEval, ObjectStorageAccess, ScheduleRunner, Timed};

/// The wrapper; `None` only for the moment [`wrap`](Self::wrap) swaps.
pub(crate) struct NewerRow(Option<Box<dyn BACnetObject>>);

impl NewerRow {
    /// Wrap what `slot` holds: a `with_object_adapter` callback.
    pub(crate) fn wrap(slot: &mut Box<dyn BACnetObject>) {
        let mut original: Box<dyn BACnetObject> = Box::new(Self(None));
        core::mem::swap(slot, &mut original);
        *slot = Box::new(Self(Some(original)));
    }

    /// The object `wrapper`, a `NewerRow`, wraps.
    pub(crate) fn unwrap(mut wrapper: Box<dyn BACnetObject>) -> Box<dyn BACnetObject> {
        let wrapper: &mut Self = wrapper
            .as_stored_any_mut(ObjectStorageAccess(()))
            .downcast_mut()
            .expect("a NewerRow");
        wrapper.0.take().expect("wrapped")
    }

    fn inner(&self) -> &dyn BACnetObject {
        self.0.as_deref().expect("wrapped")
    }

    fn inner_mut(&mut self) -> &mut Box<dyn BACnetObject> {
        self.0.as_mut().expect("wrapped")
    }
}

impl BACnetObject for NewerRow {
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
        let mut rows = self.inner().property_metadata().into_owned();
        rows.push(PropertyMetadata::new(
            PropertyIdentifier::HIGH_END_TRIM,
            PropertyConformance::Optional,
            None,
            PropertyWriteCapability::ReadOnly,
        ));
        Cow::Owned(rows)
    }

    fn timed(&mut self) -> Option<&mut dyn Timed> {
        self.inner_mut().timed()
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
