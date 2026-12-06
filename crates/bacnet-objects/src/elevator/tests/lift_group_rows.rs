//! Group_Mode, Landing_Calls and Landing_Call_Control belong to a group of
//! lifts (Table 12-76 footnote 1). The footnote doesn't settle a mixed group,
//! so a group serves them while at least one member is a Lift, and never for
//! a group of escalators only or an empty one (#2961).

use super::super::*;
use super::metadata::assert_error;
use crate::property_metadata::{PropertyPresenceCondition, is_writable_property};
use bacnet_types::enums::ErrorCode;
use bacnet_types::enums::PropertyIdentifier as P;

const LIFT_ROWS: [P; 3] = [P::GROUP_MODE, P::LANDING_CALLS, P::LANDING_CALL_CONTROL];

fn member(object_type: ObjectType, instance: u32) -> ObjectIdentifier {
    ObjectIdentifier::new(object_type, instance).unwrap()
}

fn listed(group: &ElevatorGroupObject) -> Vec<P> {
    crate::test_rows::listed(&group.property_metadata())
}

fn assert_no_lift_rows(group: &mut ElevatorGroupObject) {
    let list = listed(group);
    for p in LIFT_ROWS {
        assert!(!list.contains(&p), "{p:?} listed");
        assert!(!is_writable_property(&*group, p), "{p:?} writable");
        assert_error(
            group.read_property(p, None).unwrap_err(),
            ErrorCode::UNKNOWN_PROPERTY,
        );
        // An index on a property with no row is refused first, as the
        // server's read path does.
        assert_error(
            group.read_property(p, Some(0)).unwrap_err(),
            ErrorCode::PROPERTY_IS_NOT_AN_ARRAY,
        );
        assert_error(
            group
                .write_property(p, None, PropertyValue::Enumerated(1), None)
                .unwrap_err(),
            ErrorCode::UNKNOWN_PROPERTY,
        );
    }
    // The rows of every group stay.
    for p in [P::GROUP_ID, P::GROUP_MEMBERS, P::MACHINE_ROOM_ID] {
        assert!(list.contains(&p), "{p:?} missing");
    }
}

#[test]
fn empty_and_escalator_groups_serve_none_of_the_lift_rows() {
    let mut empty = ElevatorGroupObject::new(1, "EG-1").unwrap();
    assert!(!empty.groups_lifts());
    assert_no_lift_rows(&mut empty);

    let mut escalators = ElevatorGroupObject::new(2, "EG-2").unwrap();
    escalators
        .add_member(member(ObjectType::ESCALATOR, 1))
        .unwrap();
    escalators
        .add_member(member(ObjectType::ESCALATOR, 2))
        .unwrap();
    assert!(!escalators.groups_lifts());
    assert_no_lift_rows(&mut escalators);
}

#[test]
fn a_lift_member_admits_the_lift_rows_without_requiring_them() {
    let mut group = ElevatorGroupObject::new(1, "EG-1").unwrap();
    group.add_member(member(ObjectType::ESCALATOR, 1)).unwrap();
    assert_no_lift_rows(&mut group);
    // A mixed group: one Lift is enough.
    group.add_member(member(ObjectType::LIFT, 1)).unwrap();
    assert!(group.groups_lifts());
    let metadata = group.property_metadata();
    let tail: Vec<_> = metadata
        .iter()
        .rev()
        .take(4)
        .map(|row| row.property_identifier)
        .collect();
    assert_eq!(
        tail,
        [
            P::PROPERTY_LIST,
            P::LANDING_CALL_CONTROL,
            P::LANDING_CALLS,
            P::GROUP_MODE
        ]
    );
    for row in metadata
        .iter()
        .filter(|row| LIFT_ROWS.contains(&row.property_identifier))
    {
        assert_eq!(
            row.presence_condition,
            Some(PropertyPresenceCondition::LiftGroup)
        );
        assert!(!row.is_required(), "{:?}", row.property_identifier);
        group.read_property(row.property_identifier, None).unwrap();
    }
    group
        .write_property(P::GROUP_MODE, None, PropertyValue::Enumerated(2), None)
        .unwrap();
    assert_eq!(
        group.read_property(P::GROUP_MODE, None).unwrap(),
        PropertyValue::Enumerated(2)
    );
}
