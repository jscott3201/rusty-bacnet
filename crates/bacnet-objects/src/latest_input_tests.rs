//! An Analog, Binary or Multi-state Input back in service serves the latest
//! value its application gave it, not the one a client simulated (#3156).
//! The Binary Input's physical route and Polarity are in
//! `binary/tests/polarity.rs`.

use crate::analog::AnalogInputObject;
use crate::binary::BinaryInputObject;
use crate::multistate::MultiStateInputObject;
use crate::traits::{BACnetObject, LocalInputValue};
use bacnet_types::enums::{
    EngineeringUnits, ErrorClass, ErrorCode, PropertyIdentifier as P, Reliability,
};
use bacnet_types::error::{Error, RemoteError};
use bacnet_types::primitives::PropertyValue::{self, Boolean, Enumerated, Real, Unsigned};

/// One Input of each type, and three values of its own: what the application
/// gives before the time out of service, what it gives during it, and what a
/// client simulates. A Binary Input has only two, so its last two are equal.
fn inputs() -> [(Box<dyn BACnetObject>, [PropertyValue; 3]); 3] {
    [
        (
            Box::new(AnalogInputObject::new(1, "AI-1", EngineeringUnits::DEGREES_CELSIUS).unwrap()),
            [Real(13.0), Real(14.0), Real(99.0)],
        ),
        (
            Box::new(BinaryInputObject::new(1, "BI-1").unwrap()),
            [Enumerated(1), Enumerated(0), Enumerated(0)],
        ),
        (
            Box::new(MultiStateInputObject::new(1, "MSI-1", 3).unwrap()),
            [Unsigned(2), Unsigned(3), Unsigned(1)],
        ),
    ]
}

fn read(object: &dyn BACnetObject, property: P) -> PropertyValue {
    object.read_property(property, None).unwrap()
}

fn write(object: &mut dyn BACnetObject, property: P, value: PropertyValue) {
    object.write_property(property, None, value, None).unwrap();
}

/// The application's own route to Present_Value.
fn give(object: &mut dyn BACnetObject, value: PropertyValue) -> Result<(), Error> {
    let input = LocalInputValue::present_value(value);
    object.local_input().unwrap().apply_local_input(input)
}

fn status_flags(object: &dyn BACnetObject) -> u8 {
    match read(object, P::STATUS_FLAGS) {
        PropertyValue::BitString { data, .. } => data[0],
        other => panic!("Status_Flags read {other:?}"),
    }
}

/// The issue's three steps: 13.0 from the application, 99.0 from a client
/// while out of service, and 13.0 again once back in service.
#[test]
fn the_return_to_service_serves_the_value_given_before() {
    for (mut object, [before, _, simulated]) in inputs() {
        let object = object.as_mut();
        give(object, before.clone()).unwrap();
        write(object, P::OUT_OF_SERVICE, Boolean(true));
        write(object, P::PRESENT_VALUE, simulated.clone());
        assert_eq!(read(object, P::PRESENT_VALUE), simulated);

        write(object, P::OUT_OF_SERVICE, Boolean(false));
        assert_eq!(read(object, P::PRESENT_VALUE), before);
    }
}

/// A value given meanwhile is taken, not served, and wins over the one
/// before it. A client's TRUE over TRUE or NULL is no return to service.
#[test]
fn a_value_given_out_of_service_wins_on_the_return() {
    for (mut object, [before, during, _]) in inputs() {
        let object = object.as_mut();
        // The client simulates the first value, so the return shows.
        let simulated = before.clone();
        give(object, before).unwrap();
        write(object, P::OUT_OF_SERVICE, Boolean(true));
        write(object, P::PRESENT_VALUE, simulated.clone());
        give(object, during.clone()).unwrap();
        assert_eq!(read(object, P::PRESENT_VALUE), simulated);
        for still_out in [Boolean(true), PropertyValue::Null] {
            write(object, P::OUT_OF_SERVICE, still_out);
            assert_eq!(read(object, P::PRESENT_VALUE), simulated);
        }

        write(object, P::OUT_OF_SERVICE, Boolean(false));
        assert_eq!(read(object, P::PRESENT_VALUE), during);
        // A second time out of service returns to it too.
        write(object, P::OUT_OF_SERVICE, Boolean(true));
        write(object, P::PRESENT_VALUE, simulated);
        write(object, P::OUT_OF_SERVICE, Boolean(false));
        assert_eq!(read(object, P::PRESENT_VALUE), during);
    }
}

/// With no value from the application there is nothing to return to.
#[test]
fn an_input_never_given_a_value_keeps_the_clients() {
    // The Binary Input's first value, as its third is the initial state.
    for (mut object, [simulated, ..]) in inputs() {
        let object = object.as_mut();
        write(object, P::OUT_OF_SERVICE, Boolean(true));
        write(object, P::PRESENT_VALUE, simulated.clone());
        write(object, P::OUT_OF_SERVICE, Boolean(false));
        assert_eq!(read(object, P::PRESENT_VALUE), simulated);
    }
}

/// Reliability and Status_Flags are the object's own again: the fault and
/// the OUT_OF_SERVICE flag the client had set are gone with its value.
#[test]
fn the_return_to_service_clears_the_simulated_fault() {
    const FAULT: u8 = 0x40;
    const OUT_OF_SERVICE: u8 = 0x10;
    for (mut object, [before, during, _]) in inputs() {
        let object = object.as_mut();
        give(object, before).unwrap();
        write(object, P::OUT_OF_SERVICE, Boolean(true));
        let no_sensor = Enumerated(Reliability::NO_SENSOR.to_raw());
        write(object, P::RELIABILITY, no_sensor.clone());
        give(object, during.clone()).unwrap();
        assert_eq!(read(object, P::RELIABILITY), no_sensor);
        assert_eq!(status_flags(object), FAULT | OUT_OF_SERVICE);

        write(object, P::OUT_OF_SERVICE, Boolean(false));
        assert_eq!(read(object, P::PRESENT_VALUE), during);
        assert_eq!(
            read(object, P::RELIABILITY),
            Enumerated(Reliability::NO_FAULT_DETECTED.to_raw())
        );
        assert_eq!(status_flags(object), 0);
    }
}

/// A value the object would refuse in service is refused out of it as well,
/// and the value kept before it stays.
#[test]
fn a_refused_value_is_not_kept() {
    let refused = [
        (Real(f32::NAN), ErrorCode::VALUE_OUT_OF_RANGE),
        (Enumerated(2), ErrorCode::VALUE_OUT_OF_RANGE),
        (Unsigned(4), ErrorCode::VALUE_OUT_OF_RANGE),
    ];
    for ((mut object, [before, _, simulated]), (invalid, code)) in inputs().into_iter().zip(refused)
    {
        let object = object.as_mut();
        give(object, before.clone()).unwrap();
        write(object, P::OUT_OF_SERVICE, Boolean(true));
        write(object, P::PRESENT_VALUE, simulated);
        for (value, code) in [
            (invalid, code),
            (PropertyValue::Null, ErrorCode::INVALID_DATA_TYPE),
        ] {
            match give(object, value) {
                Err(Error::Remote(RemoteError::Error {
                    class,
                    code: actual,
                })) => {
                    assert_eq!((class, actual), (ErrorClass::PROPERTY, code));
                }
                other => panic!("expected a refusal, got {other:?}"),
            }
        }
        write(object, P::OUT_OF_SERVICE, Boolean(false));
        assert_eq!(read(object, P::PRESENT_VALUE), before);
    }
}

/// The low-level setter gives the application's value in service, and a
/// simulated one out of it, as the Binary Input's always has.
#[test]
fn the_low_level_setter_is_kept_only_in_service() {
    let mut ai = AnalogInputObject::new(1, "AI-1", EngineeringUnits::DEGREES_CELSIUS).unwrap();
    ai.set_present_value(13.0);
    write(&mut ai, P::OUT_OF_SERVICE, Boolean(true));
    ai.set_present_value(99.0);
    assert_eq!(read(&ai, P::PRESENT_VALUE), Real(99.0));
    write(&mut ai, P::OUT_OF_SERVICE, Boolean(false));
    assert_eq!(read(&ai, P::PRESENT_VALUE), Real(13.0));

    let mut msi = MultiStateInputObject::new(1, "MSI-1", 3).unwrap();
    msi.set_present_value(2);
    write(&mut msi, P::OUT_OF_SERVICE, Boolean(true));
    msi.set_present_value(3);
    assert_eq!(read(&msi, P::PRESENT_VALUE), Unsigned(3));
    write(&mut msi, P::OUT_OF_SERVICE, Boolean(false));
    assert_eq!(read(&msi, P::PRESENT_VALUE), Unsigned(2));
}

/// The state a Multi-state Input returns to is one it holds: a client can't
/// write a State_Text too short for it. The application's own
/// `set_number_of_states` can strand it, as it can Present_Value in service,
/// and the return then reports the fault (Clause 12.18.11).
#[test]
fn a_multi_state_inputs_kept_state_counts_as_held() {
    let texts = |count: u32| {
        let text = |state| PropertyValue::CharacterString(format!("state {state}"));
        PropertyValue::List((1..=count).map(text).collect())
    };
    let mut msi = MultiStateInputObject::new(1, "MSI-1", 3).unwrap();
    write(&mut msi, P::OUT_OF_SERVICE, Boolean(true));
    give(&mut msi, Unsigned(3)).unwrap();
    assert_eq!(read(&msi, P::PRESENT_VALUE), Unsigned(1));
    let refused = msi.write_property(P::STATE_TEXT, None, texts(2), None);
    assert!(
        matches!(
            refused,
            Err(Error::Remote(RemoteError::Error { code, .. }))
                if code == ErrorCode::VALUE_OUT_OF_RANGE
        ),
        "got {refused:?}"
    );
    write(&mut msi, P::STATE_TEXT, texts(3));

    msi.set_number_of_states(2).unwrap();
    write(&mut msi, P::OUT_OF_SERVICE, Boolean(false));
    assert_eq!(read(&msi, P::PRESENT_VALUE), Unsigned(3));
    assert_eq!(
        read(&msi, P::RELIABILITY),
        Enumerated(Reliability::MULTI_STATE_OUT_OF_RANGE.to_raw())
    );
    // The next state in range clears it.
    give(&mut msi, Unsigned(2)).unwrap();
    assert_eq!(
        read(&msi, P::RELIABILITY),
        Enumerated(Reliability::NO_FAULT_DETECTED.to_raw())
    );
}
