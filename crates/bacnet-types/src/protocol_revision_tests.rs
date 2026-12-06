//! The claim's checks against the revision marks of the enum tables (#2848).

use super::*;
use crate::enums::EngineeringUnits;

/// A member without a mark is revision 22, a marked one its revision, an
/// unconfirmed one and an unnamed value `None`.
#[test]
fn a_member_reports_the_revision_it_is_marked_with() {
    assert_eq!(ObjectType::ANALOG_INPUT.introduced_in(), Some(22));
    assert_eq!(ObjectType::AUDIT_REPORTER.introduced_in(), Some(22));
    assert_eq!(ObjectType::COLOR.introduced_in(), Some(24));
    assert_eq!(ObjectType::COLOR_TEMPERATURE.introduced_in(), Some(24));
    assert_eq!(ObjectType::from_raw(65).introduced_in(), None);
    assert_eq!(EngineeringUnits::PER_DAY.introduced_in(), Some(26));
    assert_eq!(EngineeringUnits::PICOSECONDS.introduced_in(), None);
    assert_eq!(EngineeringUnits::from_raw(47957).introduced_in(), None);
}

/// Each step defines exactly the standard object types marked at or below
/// it, and its supported-types string is just long enough for them.
#[test]
fn the_object_types_of_each_step_follow_the_marks() {
    for &step in ProtocolRevision::LADDER {
        let mut highest = 0;
        for raw in 0..128 {
            let object_type = ObjectType::from_raw(raw);
            let marked = object_type
                .introduced_in()
                .is_some_and(|revision| revision <= step.get());
            let removed = object_type == ObjectType::NETWORK_SECURITY;
            assert_eq!(
                step.defines_object_type(object_type),
                marked && !removed,
                "{object_type} at {step}"
            );
            if marked {
                highest = raw as usize;
            }
        }
        assert_eq!(step.object_types_supported_bits(), highest + 1, "{step}");
    }
}

/// The services-supported string of each step is as long as the services
/// marked at or below it need.
#[test]
fn the_services_supported_length_follows_the_marks() {
    for &step in ProtocolRevision::LADDER {
        let bits = ServiceSupported::ALL_NAMED
            .iter()
            .filter(|(_, service)| service.introduced_in().is_some_and(|r| r <= step.get()))
            .map(|(_, service)| usize::from(service.to_raw()) + 1)
            .max();
        assert_eq!(bits, Some(step.services_supported_bits()), "{step}");
    }
}

/// 135-2020 numbers the identifiers up to 507; everything named past it is
/// marked with a later revision, and the claim follows the mark.
#[test]
fn every_property_past_the_2020_set_is_marked() {
    let last_of_2020 = PropertyIdentifier::DEVICE_UUID.to_raw();
    for &(name, property) in PropertyIdentifier::ALL_NAMED {
        let revision = property.introduced_in();
        if property.to_raw() <= last_of_2020 {
            assert_eq!(revision, Some(22), "{name}");
        } else {
            let revision = revision.unwrap_or_else(|| panic!("{name} has no revision"));
            assert!(revision > 22, "{name}");
            assert_eq!(
                ProtocolRevision::introducing_property(property),
                ProtocolRevision::lowest_step_from(revision),
                "{name}"
            );
        }
    }
}

#[test]
fn the_lowest_step_from_a_revision() {
    assert_eq!(
        ProtocolRevision::lowest_step_from(0),
        Some(ProtocolRevision::R22)
    );
    assert_eq!(
        ProtocolRevision::lowest_step_from(22),
        Some(ProtocolRevision::R22)
    );
    assert_eq!(
        ProtocolRevision::lowest_step_from(23),
        Some(ProtocolRevision::R23)
    );
    assert_eq!(
        ProtocolRevision::lowest_step_from(24),
        Some(ProtocolRevision::R24)
    );
    assert_eq!(ProtocolRevision::lowest_step_from(25), None);
}
