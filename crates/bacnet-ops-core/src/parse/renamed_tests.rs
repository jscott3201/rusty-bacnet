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

/// Every rename #2848 made, written out by name: the 25 old names that
/// bacnet-types' `newest_names_tests` asserts gone. Each has its row, and
/// its hint prints the expected new name, so a row dropped or pointed at
/// another value fails here. A later rename adds its old name to both
/// lists.
#[test]
fn every_rename_has_its_hint() {
    const RENAMES: [(&str, &str, &str); 25] = [
        ("PropertyIdentifier", "MAX_MASTER", "max-manager"),
        (
            "PropertyIdentifier",
            "AUTO_SLAVE_DISCOVERY",
            "auto-subordinate-discovery",
        ),
        (
            "PropertyIdentifier",
            "MANUAL_SLAVE_ADDRESS_BINDING",
            "manual-subordinate-address-binding",
        ),
        (
            "PropertyIdentifier",
            "SLAVE_ADDRESS_BINDING",
            "subordinate-address-binding",
        ),
        (
            "PropertyIdentifier",
            "SLAVE_PROXY_ENABLE",
            "subordinate-proxy-enable",
        ),
        (
            "NetworkPortCommand",
            "RESTART_SLAVE_DISCOVERY",
            "restart-subordinate-discovery",
        ),
        ("EngineeringUnits", "DEGREES_KELVIN", "kelvin"),
        ("EngineeringUnits", "DELTA_DEGREES_KELVIN", "delta-kelvin"),
        (
            "EngineeringUnits",
            "JOULES_PER_DEGREE_KELVIN",
            "joules-per-kelvin",
        ),
        (
            "EngineeringUnits",
            "JOULES_PER_KILOGRAM_DEGREE_KELVIN",
            "joules-per-kilogram-kelvin",
        ),
        (
            "EngineeringUnits",
            "WATTS_PER_SQUARE_METER_DEGREE_KELVIN",
            "watts-per-square-meter-kelvin",
        ),
        (
            "EngineeringUnits",
            "KILOJOULES_PER_DEGREE_KELVIN",
            "kilojoules-per-kelvin",
        ),
        (
            "EngineeringUnits",
            "MEGAJOULES_PER_DEGREE_KELVIN",
            "megajoules-per-kelvin",
        ),
        (
            "EngineeringUnits",
            "VOLTS_PER_DEGREE_KELVIN",
            "volts-per-kelvin",
        ),
        (
            "EngineeringUnits",
            "DEGREES_KELVIN_PER_HOUR",
            "kelvin-per-hour",
        ),
        (
            "EngineeringUnits",
            "DEGREES_KELVIN_PER_MINUTE",
            "kelvin-per-minute",
        ),
        (
            "EngineeringUnits",
            "WATTS_PER_METER_PER_DEGREE_KELVIN",
            "watts-per-meter-per-kelvin",
        ),
        (
            "EngineeringUnits",
            "MINUTES_PER_DEGREE_KELVIN",
            "minutes-per-kelvin",
        ),
        ("EngineeringUnits", "JOULE_PER_HOURS", "joules-per-hour"),
        (
            "EngineeringUnits",
            "WATT_HOURS_REACTIVE",
            "watt-reactive-hours",
        ),
        (
            "EngineeringUnits",
            "KILOWATT_HOURS_REACTIVE",
            "kilowatt-reactive-hours",
        ),
        (
            "EngineeringUnits",
            "MEGAWATT_HOURS_REACTIVE",
            "megawatt-reactive-hours",
        ),
        (
            "EngineeringUnits",
            "VOLT_AMPERE_HOURS_REACTIVE",
            "volt-ampere-reactive-hours",
        ),
        (
            "EngineeringUnits",
            "KILOVOLT_AMPERE_HOURS_REACTIVE",
            "kilovolt-ampere-reactive-hours",
        ),
        (
            "EngineeringUnits",
            "MEGAVOLT_AMPERE_HOURS_REACTIVE",
            "megavolt-ampere-reactive-hours",
        ),
    ];
    assert_eq!(RENAMED.len(), RENAMES.len(), "one row per rename");
    for (of, old, new) in RENAMES {
        assert_eq!(now_called(of, old).as_deref(), Some(new), "{of} {old}");
    }
}
