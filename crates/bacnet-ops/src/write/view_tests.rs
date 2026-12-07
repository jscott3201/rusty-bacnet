//! Which objects keep a Priority_Array, and its slots as octets.

use bacnet_encoding::primitives::encode_property_value;
use bacnet_types::enums::ObjectType as O;
use bacnet_types::primitives::PropertyValue;
use bytes::BytesMut;

use super::{elements, keeps_priorities};

/// A Channel has no Priority_Array of its own; the others that may
/// command do.
#[test]
fn every_commandable_type_but_a_channel_keeps_priorities() {
    assert!(!keeps_priorities(O::CHANNEL));
    assert!(keeps_priorities(O::ANALOG_VALUE) && keeps_priorities(O::ANALOG_OUTPUT));
    assert!(!keeps_priorities(O::ANALOG_INPUT));
}

/// Sixteen slots are sixteen runs of octets, each a slot as sent; octets
/// that don't decode give none.
#[test]
fn a_priority_array_splits_into_its_slots() {
    let mut slots = vec![PropertyValue::Null; 16];
    slots[3] = PropertyValue::Real(4.0);
    let mut octets = BytesMut::new();
    for slot in &slots {
        encode_property_value(&mut octets, slot).unwrap();
    }
    let split = elements(&octets).unwrap();
    assert_eq!(split.len(), 16);
    assert_eq!(split[0], [0x00]);
    assert_eq!(split[3], [0x44, 0x40, 0x80, 0x00, 0x00]);
    assert_eq!(elements(&[0xFF]), None);
}
