//! `ResolvedEnum::enumeration`: the names a property's enumeration offers.

use super::super::*;

#[test]
fn a_resolved_enum_lists_its_enumeration() {
    let (name, values) = ResolvedEnum::from_property(PropertyIdentifier::FILE_ACCESS_METHOD, 7)
        .enumeration()
        .unwrap();
    assert_eq!(name, "FileAccessMethod");
    assert_eq!(values, [("RECORD_ACCESS", 0), ("STREAM_ACCESS", 1)]);
    // The one u8-backed enumeration widens its values.
    let (name, values) = ResolvedEnum::from_property(PropertyIdentifier::SEGMENTATION_SUPPORTED, 0)
        .enumeration()
        .unwrap();
    assert_eq!(name, "Segmentation");
    assert!(values.contains(&("NO_SEGMENTATION", 3)));
    assert_eq!(ResolvedEnum::Unknown(4).enumeration(), None);
}

#[test]
fn a_resolved_enum_names_another_value_of_its_enumeration() {
    let event_state = ResolvedEnum::from_property(PropertyIdentifier::EVENT_STATE, 0);
    assert_eq!(event_state.value_name(2), Some("OFFNORMAL"));
    // A vendor's value has no name.
    assert_eq!(event_state.value_name(600), None);
    // The u8-backed enumeration names nothing past a u8.
    let segmentation = ResolvedEnum::from_property(PropertyIdentifier::SEGMENTATION_SUPPORTED, 0);
    assert_eq!(segmentation.value_name(3), Some("NO_SEGMENTATION"));
    assert_eq!(segmentation.value_name(259), None);
    // The variants only an object type gives.
    let lighting = ResolvedEnum::BinaryLightingPV(BinaryLightingPV::OFF);
    assert_eq!(lighting.value_name(4), Some("WARN_RELINQUISH"));
    assert_eq!(
        ResolvedEnum::DoorValue(DoorValue::LOCK).value_name(2),
        Some("PULSE_UNLOCK")
    );
    assert_eq!(
        ResolvedEnum::ShedState(ShedState::SHED_INACTIVE).value_name(3),
        Some("SHED_NON_COMPLIANT")
    );
    assert_eq!(ResolvedEnum::Unknown(2).value_name(2), None);
}
