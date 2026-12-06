//! An old name is refused wherever a name is typed, and the error gives
//! the new one (#2848).

use bacnet_types::enums::ObjectType;
use bacnet_types::primitives::PropertyValue;

use super::*;
use crate::label::kebab;
use crate::parse::{parse_property, parse_value_for};

/// Every old name is gone from its enumeration, and its value has a name:
/// the hint never points at an old name or at nothing.
#[test]
fn every_old_name_is_gone_and_its_value_named() {
    for &(of, old, value) in RENAMED {
        let new = current_name(of, value).unwrap_or_else(|| panic!("{of} {value}"));
        assert_ne!(new, old);
        let gone = match of {
            "PropertyIdentifier" => old.parse::<P>().is_err(),
            "NetworkPortCommand" => old.parse::<NetworkPortCommand>().is_err(),
            "EngineeringUnits" => old.parse::<U>().is_err(),
            _ => panic!("{of}"),
        };
        assert!(gone, "{of} {old} still parses");
    }
}

/// The five MS/TP properties: the old spelling, in any case and with
/// either separator, is refused with the new one, which parses back to
/// the same property.
#[test]
fn an_old_property_spelling_is_refused_with_the_new_one() {
    for (old, property) in [
        ("max-master", P::MAX_MANAGER),
        ("auto-slave-discovery", P::AUTO_SUBORDINATE_DISCOVERY),
        (
            "manual-slave-address-binding",
            P::MANUAL_SUBORDINATE_ADDRESS_BINDING,
        ),
        ("slave-address-binding", P::SUBORDINATE_ADDRESS_BINDING),
        ("slave-proxy-enable", P::SUBORDINATE_PROXY_ENABLE),
    ] {
        let new = kebab(property);
        for typed in [old.to_string(), old.to_uppercase().replace('-', "_")] {
            let error = parse_property(&typed).unwrap_err();
            assert_eq!(
                error,
                format!("unknown property: '{typed}'; it is now '{new}'")
            );
        }
        assert_eq!(parse_property(&new), Ok((property, None)));
        assert_eq!(
            parse_property(&format!("{new}[1]")),
            Ok((property, Some(1)))
        );
    }
    // A mistyped name that is no old name gets no hint.
    assert_eq!(
        parse_property("max-mastr").unwrap_err(),
        "unknown property: 'max-mastr'"
    );
}

/// A unit or a Network Port command typed as a value by its old name is
/// refused with the new one; the new one writes the same number.
#[test]
fn an_old_value_name_is_refused_with_the_new_one() {
    for (object_type, property, old, new, raw) in [
        (
            ObjectType::ANALOG_INPUT,
            P::UNITS,
            "degrees-kelvin",
            "kelvin",
            63,
        ),
        (
            ObjectType::ANALOG_VALUE,
            P::UNITS,
            "KILOWATT_HOURS_REACTIVE",
            "kilowatt-reactive-hours",
            204,
        ),
        (
            ObjectType::ANALOG_INPUT,
            P::UNITS,
            "joule-per-hours",
            "joules-per-hour",
            247,
        ),
        (
            ObjectType::NETWORK_PORT,
            P::COMMAND,
            "restart-slave-discovery",
            "restart-subordinate-discovery",
            3,
        ),
    ] {
        let error = parse_value_for(object_type, property, None, old).unwrap_err();
        assert!(
            error.ends_with(&format!("'{old}'; it is now '{new}'")),
            "{error}"
        );
        assert_eq!(
            parse_value_for(object_type, property, None, new),
            Ok(PropertyValue::Enumerated(raw))
        );
    }
    // A mistyped unit that is no old name still gets the nearest names.
    let error = parse_value_for(ObjectType::ANALOG_INPUT, P::UNITS, None, "kelvn").unwrap_err();
    assert!(
        error.contains("nearest") && !error.contains("it is now"),
        "{error}"
    );
}
