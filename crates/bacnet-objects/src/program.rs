//! Program object (type 16) per ASHRAE 135-2020 Clause 12.22.
//!
//! The Program object represents an application program running within
//! a BACnet device. It exposes the program's lifecycle state.

use crate::prelude::*;
use alloc::borrow::Cow;
use bacnet_types::enums::{ObjectType, PropertyIdentifier, Reliability};
use bacnet_types::error::Error;
use bacnet_types::primitives::{ObjectIdentifier, PropertyValue, StatusFlags};

use crate::common::{self, read_common_properties};
use crate::traits::BACnetObject;

mod metadata;

/// The largest standard BACnetProgramState (UNLOADING).
const PROGRAM_STATE_MAX: u32 = 5;

/// BACnet Program object — represents an application program lifecycle.
pub struct ProgramObject {
    oid: ObjectIdentifier,
    name: String,
    description: String,
    program_state: u32,
    program_change: u32,
    reason_for_halt: u32,
    status_flags: StatusFlags,
    out_of_service: bool,
    reliability: Reliability,
}

impl ProgramObject {
    /// Create a new Program object in the idle state.
    pub fn new(instance: u32, name: impl Into<String>) -> Result<Self, Error> {
        let oid = ObjectIdentifier::new(ObjectType::PROGRAM, instance)?;
        Ok(Self {
            oid,
            name: name.into(),
            description: String::new(),
            program_state: 0, // idle
            program_change: 0,
            reason_for_halt: 0,
            status_flags: StatusFlags::empty(),
            out_of_service: false,
            reliability: Reliability::NO_FAULT_DETECTED,
        })
    }

    /// Set the program state. Program_State is read-only on the network
    /// (Clause 12.22.4): a client asks for a change through Program_Change,
    /// and the application that runs the program reports the new state here,
    /// or through [`LocalInputValue::ProgramState`] on a served object.
    ///
    /// [`LocalInputValue::ProgramState`]: crate::traits::LocalInputValue::ProgramState
    pub fn set_program_state(&mut self, state: u32) {
        self.program_state = state;
    }

    /// Set the reason for halt.
    pub fn set_reason_for_halt(&mut self, reason: u32) {
        self.reason_for_halt = reason;
    }
}

impl BACnetObject for ProgramObject {
    crate::traits::no_event_standing!();

    fn object_identifier(&self) -> ObjectIdentifier {
        self.oid
    }

    fn object_name(&self) -> &str {
        &self.name
    }

    fn read_property(
        &self,
        property: PropertyIdentifier,
        array_index: Option<u32>,
    ) -> Result<PropertyValue, Error> {
        crate::property_metadata::check_read_array_index(self, property, array_index)?;
        if let Some(result) = read_common_properties!(self, property, array_index) {
            return result;
        }
        match property {
            p if p == PropertyIdentifier::OBJECT_TYPE => {
                Ok(PropertyValue::Enumerated(ObjectType::PROGRAM.to_raw()))
            }
            p if p == PropertyIdentifier::PROGRAM_STATE => {
                Ok(PropertyValue::Enumerated(self.program_state))
            }
            p if p == PropertyIdentifier::PROGRAM_CHANGE => {
                Ok(PropertyValue::Enumerated(self.program_change))
            }
            p if p == PropertyIdentifier::REASON_FOR_HALT => {
                Ok(PropertyValue::Enumerated(self.reason_for_halt))
            }
            _ => Err(common::unknown_property_error()),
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
        if let Some(result) =
            common::write_out_of_service(&mut self.out_of_service, property, &value)
        {
            return result;
        }
        if let Some(result) = common::write_description(&mut self.description, property, &value) {
            return result;
        }
        match property {
            p if p == PropertyIdentifier::PROGRAM_CHANGE => {
                if let PropertyValue::Enumerated(v) = value {
                    self.program_change = v;
                    Ok(())
                } else {
                    Err(common::invalid_data_type_error())
                }
            }
            _ => Err(crate::common::unhandled_write_error(
                self.property_metadata().as_ref(),
                property,
            )),
        }
    }

    fn property_metadata(&self) -> Cow<'_, [crate::property_metadata::PropertyMetadata]> {
        metadata::for_object(self)
    }

    fn local_input(&mut self) -> Option<&mut dyn crate::traits::LocalInput> {
        Some(self)
    }
}

/// The state the application's program reports, in or out of service: the
/// Program has no simulated Program_State.
impl crate::traits::LocalInput for ProgramObject {
    fn apply_local_input(&mut self, input: crate::traits::LocalInputValue) -> Result<(), Error> {
        let crate::traits::LocalInputValue::ProgramState(value) = input else {
            return Err(crate::traits::not_supported());
        };
        let PropertyValue::Enumerated(state) = value else {
            return Err(common::invalid_data_type_error());
        };
        if state > PROGRAM_STATE_MAX {
            return Err(common::value_out_of_range_error());
        }
        self.program_state = state;
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn program_create_and_read_defaults() {
        let prog = ProgramObject::new(1, "PRG-1").unwrap();
        assert_eq!(prog.object_name(), "PRG-1");
        assert_eq!(
            prog.read_property(PropertyIdentifier::PROGRAM_STATE, None)
                .unwrap(),
            PropertyValue::Enumerated(0)
        );
        assert_eq!(
            prog.read_property(PropertyIdentifier::PROGRAM_CHANGE, None)
                .unwrap(),
            PropertyValue::Enumerated(0)
        );
        assert_eq!(
            prog.read_property(PropertyIdentifier::REASON_FOR_HALT, None)
                .unwrap(),
            PropertyValue::Enumerated(0)
        );
    }

    #[test]
    fn program_object_type() {
        let prog = ProgramObject::new(1, "PRG-1").unwrap();
        assert_eq!(
            prog.read_property(PropertyIdentifier::OBJECT_TYPE, None)
                .unwrap(),
            PropertyValue::Enumerated(ObjectType::PROGRAM.to_raw())
        );
    }

    #[test]
    fn program_state_write_is_refused() {
        let mut prog = ProgramObject::new(1, "PRG-1").unwrap();
        for value in [PropertyValue::Enumerated(2), PropertyValue::Unsigned(2)] {
            let error = prog
                .write_property(PropertyIdentifier::PROGRAM_STATE, None, value, None)
                .unwrap_err();
            assert!(
                matches!(error, Error::Remote(bacnet_types::error::RemoteError::Error { code, .. })
                    if code == bacnet_types::enums::ErrorCode::WRITE_ACCESS_DENIED),
                "{error:?}"
            );
        }
        assert_eq!(
            prog.read_property(PropertyIdentifier::PROGRAM_STATE, None)
                .unwrap(),
            PropertyValue::Enumerated(0)
        );
    }

    #[test]
    fn program_state_local_input_sets_a_standard_state() {
        use crate::traits::LocalInputValue;
        let mut prog = ProgramObject::new(1, "PRG-1").unwrap();
        let mut apply = |value| {
            prog.local_input()
                .unwrap()
                .apply_local_input(LocalInputValue::ProgramState(value))
        };
        apply(PropertyValue::Enumerated(2)).unwrap();
        let code = |result: Result<(), Error>| match result {
            Err(Error::Remote(bacnet_types::error::RemoteError::Error { code, .. })) => code,
            other => panic!("{other:?}"),
        };
        assert_eq!(
            code(apply(PropertyValue::Enumerated(6))),
            bacnet_types::enums::ErrorCode::VALUE_OUT_OF_RANGE
        );
        assert_eq!(
            code(apply(PropertyValue::Unsigned(1))),
            bacnet_types::enums::ErrorCode::INVALID_DATA_TYPE
        );
        assert_eq!(
            prog.read_property(PropertyIdentifier::PROGRAM_STATE, None)
                .unwrap(),
            PropertyValue::Enumerated(2)
        );
    }

    #[test]
    fn program_write_program_change() {
        let mut prog = ProgramObject::new(1, "PRG-1").unwrap();
        prog.write_property(
            PropertyIdentifier::PROGRAM_CHANGE,
            None,
            PropertyValue::Enumerated(1),
            None,
        )
        .unwrap();
        assert_eq!(
            prog.read_property(PropertyIdentifier::PROGRAM_CHANGE, None)
                .unwrap(),
            PropertyValue::Enumerated(1)
        );
    }

    #[test]
    fn program_set_program_state() {
        let mut prog = ProgramObject::new(1, "PRG-1").unwrap();
        prog.set_program_state(4);
        assert_eq!(
            prog.read_property(PropertyIdentifier::PROGRAM_STATE, None)
                .unwrap(),
            PropertyValue::Enumerated(4)
        );
    }

    #[test]
    fn program_set_reason_for_halt() {
        let mut prog = ProgramObject::new(1, "PRG-1").unwrap();
        prog.set_reason_for_halt(3);
        assert_eq!(
            prog.read_property(PropertyIdentifier::REASON_FOR_HALT, None)
                .unwrap(),
            PropertyValue::Enumerated(3)
        );
    }

    #[test]
    fn program_property_list() {
        let prog = ProgramObject::new(1, "PRG-1").unwrap();
        let list = crate::test_rows::listed(&prog.property_metadata());
        assert!(list.contains(&PropertyIdentifier::PROGRAM_STATE));
        assert!(list.contains(&PropertyIdentifier::PROGRAM_CHANGE));
        assert!(list.contains(&PropertyIdentifier::REASON_FOR_HALT));
    }

    #[test]
    fn program_write_description() {
        let mut prog = ProgramObject::new(1, "PRG-1").unwrap();
        prog.write_property(
            PropertyIdentifier::DESCRIPTION,
            None,
            PropertyValue::CharacterString("Test program".into()),
            None,
        )
        .unwrap();
        assert_eq!(
            prog.read_property(PropertyIdentifier::DESCRIPTION, None)
                .unwrap(),
            PropertyValue::CharacterString("Test program".into())
        );
    }
}
