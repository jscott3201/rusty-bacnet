//! Reporter property projection, separated to keep audit.rs within the LOC cap.

use super::*;
use crate::host::{AuditReporterRuntime, AuditReporterState};

impl BACnetObject for AuditReporterObject {
    crate::traits::no_event_standing!();

    fn audit_reporter(&self) -> Option<&AuditReporterObject> {
        Some(self)
    }

    fn audit_reporter_mut(&mut self) -> Option<AuditReporterAuthority<'_>> {
        Some(AuditReporterAuthority::new(self))
    }

    fn object_identifier(&self) -> ObjectIdentifier {
        self.oid
    }

    fn object_name(&self) -> &str {
        &self.name
    }

    fn property_metadata(&self) -> Cow<'_, [PropertyMetadata]> {
        reporter_metadata::effective_properties(
            self.configuration().monitored_objects.is_some(),
            self.configuration().maximum_send_delay.is_some(),
        )
    }

    fn read_property(
        &self,
        property: PropertyIdentifier,
        array_index: Option<u32>,
    ) -> Result<PropertyValue, Error> {
        crate::property_metadata::check_read_array_index(self, property, array_index)?;
        let configuration = self.configuration();
        match property {
            p if p == PropertyIdentifier::OBJECT_IDENTIFIER => {
                Ok(PropertyValue::ObjectIdentifier(self.oid))
            }
            p if p == PropertyIdentifier::OBJECT_NAME => {
                Ok(PropertyValue::CharacterString(self.name.clone()))
            }
            p if p == PropertyIdentifier::DESCRIPTION => Ok(PropertyValue::CharacterString(
                configuration.description.clone(),
            )),
            p if p == PropertyIdentifier::OBJECT_TYPE => Ok(PropertyValue::Enumerated(
                ObjectType::AUDIT_REPORTER.to_raw(),
            )),
            p if p == PropertyIdentifier::STATUS_FLAGS => Ok(PropertyValue::BitString {
                unused_bits: 4,
                data: vec![if self.reliability() == Reliability::NO_FAULT_DETECTED {
                    0
                } else {
                    0x40
                }],
            }),
            p if p == PropertyIdentifier::RELIABILITY => {
                Ok(PropertyValue::Enumerated(self.reliability().to_raw()))
            }
            p if p == PropertyIdentifier::EVENT_STATE => {
                Ok(PropertyValue::Enumerated(EventState::NORMAL.to_raw()))
            }
            p if p == PropertyIdentifier::AUDIT_LEVEL => Ok(PropertyValue::Enumerated(
                configuration.audit_level.to_raw(),
            )),
            p if p == PropertyIdentifier::AUDIT_SOURCE_REPORTER => {
                Ok(PropertyValue::Boolean(false))
            }
            p if p == PropertyIdentifier::AUDITABLE_OPERATIONS => {
                let (unused_bits, data) = configuration.auditable_operations.to_bacnet();
                Ok(PropertyValue::BitString { unused_bits, data })
            }
            p if p == PropertyIdentifier::AUDIT_PRIORITY_FILTER => {
                let (unused_bits, data) = configuration.audit_priority_filter.to_bacnet();
                Ok(PropertyValue::BitString { unused_bits, data })
            }
            p if p == PropertyIdentifier::ISSUE_CONFIRMED_NOTIFICATIONS => {
                Ok(PropertyValue::Boolean(self.status.confirmed()))
            }
            p if p == PropertyIdentifier::MONITORED_OBJECTS
                && configuration.monitored_objects.is_some() =>
            {
                let selectors = configuration
                    .monitored_objects
                    .as_ref()
                    .expect("presence checked");
                match array_index {
                    None => Ok(PropertyValue::List(
                        selectors
                            .iter()
                            .map(BACnetObjectSelector::encode_property_value)
                            .collect(),
                    )),
                    Some(0) => Ok(PropertyValue::Unsigned(selectors.len() as u64)),
                    Some(index) => selectors
                        .get((index - 1) as usize)
                        .map(BACnetObjectSelector::encode_property_value)
                        .ok_or_else(crate::common::invalid_array_index_error),
                }
            }
            p if matches!(
                p,
                PropertyIdentifier::MAXIMUM_SEND_DELAY | PropertyIdentifier::SEND_NOW
            ) && configuration.maximum_send_delay.is_some() =>
            {
                if array_index.is_some() {
                    return Err(crate::common::property_is_not_an_array_error());
                }
                if p == PropertyIdentifier::SEND_NOW {
                    Ok(PropertyValue::Boolean(self.status.send_now()))
                } else {
                    Ok(PropertyValue::Unsigned(u64::from(
                        configuration.maximum_send_delay.unwrap().seconds(),
                    )))
                }
            }
            p if p == PropertyIdentifier::PROPERTY_LIST => {
                read_property_list(&self.property_metadata(), array_index)
            }
            _ => Err(Error::protocol(
                ErrorClass::PROPERTY,
                ErrorCode::UNKNOWN_PROPERTY,
            )),
        }
    }

    fn write_property(
        &mut self,
        property: PropertyIdentifier,
        array_index: Option<u32>,
        value: PropertyValue,
        _priority: Option<u8>,
    ) -> Result<(), Error> {
        crate::property_metadata::check_write_array_index(&*self, property, array_index)?;
        if matches!(
            property,
            PropertyIdentifier::DESCRIPTION
                | PropertyIdentifier::MAXIMUM_SEND_DELAY
                | PropertyIdentifier::SEND_NOW
        ) {
            return AuditReporterAuthority::new(self).write_property(
                property,
                value,
                array_index,
                None,
            );
        }
        Err(crate::common::unhandled_write_error(
            self.property_metadata().as_ref(),
            property,
        ))
    }

    fn timed(&mut self) -> Option<&mut dyn crate::traits::Timed> {
        Some(self)
    }
}

impl crate::traits::Timed for AuditReporterObject {
    fn bind_clocks(&mut self, clocks: &crate::traits::Clocks) {
        self.clock = clocks.clock.clone();
    }
}

#[cfg(test)]
#[path = "source_reporter_tests.rs"]
mod source_reporter_tests;
