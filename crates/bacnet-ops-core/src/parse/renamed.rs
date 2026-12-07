//! The names later addenda took away from older members (#2848), kept only
//! to say what such a name is called now. None of them parses: a typed old
//! name is refused, and the error gives the new one.

use bacnet_types::enums::{EngineeringUnits as U, NetworkPortCommand, PropertyIdentifier as P};

use super::typed::folded;

/// Each old name with the enumeration it belonged to, as
/// `ResolvedEnum::enumeration` names it, and the value it named.
const RENAMED: &[(&str, &str, u32)] = &[
    // The MS/TP role terms of Addendum 135-2020ce.
    ("PropertyIdentifier", "MAX_MASTER", P::MAX_MANAGER.to_raw()),
    (
        "PropertyIdentifier",
        "AUTO_SLAVE_DISCOVERY",
        P::AUTO_SUBORDINATE_DISCOVERY.to_raw(),
    ),
    (
        "PropertyIdentifier",
        "MANUAL_SLAVE_ADDRESS_BINDING",
        P::MANUAL_SUBORDINATE_ADDRESS_BINDING.to_raw(),
    ),
    (
        "PropertyIdentifier",
        "SLAVE_ADDRESS_BINDING",
        P::SUBORDINATE_ADDRESS_BINDING.to_raw(),
    ),
    (
        "PropertyIdentifier",
        "SLAVE_PROXY_ENABLE",
        P::SUBORDINATE_PROXY_ENABLE.to_raw(),
    ),
    (
        "NetworkPortCommand",
        "RESTART_SLAVE_DISCOVERY",
        NetworkPortCommand::RESTART_SUBORDINATE_DISCOVERY.to_raw(),
    ),
    // The unit names of Addendum 135-2020cn.
    ("EngineeringUnits", "DEGREES_KELVIN", U::KELVIN.to_raw()),
    (
        "EngineeringUnits",
        "DELTA_DEGREES_KELVIN",
        U::DELTA_KELVIN.to_raw(),
    ),
    (
        "EngineeringUnits",
        "JOULES_PER_DEGREE_KELVIN",
        U::JOULES_PER_KELVIN.to_raw(),
    ),
    (
        "EngineeringUnits",
        "JOULES_PER_KILOGRAM_DEGREE_KELVIN",
        U::JOULES_PER_KILOGRAM_KELVIN.to_raw(),
    ),
    (
        "EngineeringUnits",
        "WATTS_PER_SQUARE_METER_DEGREE_KELVIN",
        U::WATTS_PER_SQUARE_METER_KELVIN.to_raw(),
    ),
    (
        "EngineeringUnits",
        "KILOJOULES_PER_DEGREE_KELVIN",
        U::KILOJOULES_PER_KELVIN.to_raw(),
    ),
    (
        "EngineeringUnits",
        "MEGAJOULES_PER_DEGREE_KELVIN",
        U::MEGAJOULES_PER_KELVIN.to_raw(),
    ),
    (
        "EngineeringUnits",
        "VOLTS_PER_DEGREE_KELVIN",
        U::VOLTS_PER_KELVIN.to_raw(),
    ),
    (
        "EngineeringUnits",
        "DEGREES_KELVIN_PER_HOUR",
        U::KELVIN_PER_HOUR.to_raw(),
    ),
    (
        "EngineeringUnits",
        "DEGREES_KELVIN_PER_MINUTE",
        U::KELVIN_PER_MINUTE.to_raw(),
    ),
    (
        "EngineeringUnits",
        "WATTS_PER_METER_PER_DEGREE_KELVIN",
        U::WATTS_PER_METER_PER_KELVIN.to_raw(),
    ),
    (
        "EngineeringUnits",
        "MINUTES_PER_DEGREE_KELVIN",
        U::MINUTES_PER_KELVIN.to_raw(),
    ),
    (
        "EngineeringUnits",
        "JOULE_PER_HOURS",
        U::JOULES_PER_HOUR.to_raw(),
    ),
    (
        "EngineeringUnits",
        "WATT_HOURS_REACTIVE",
        U::WATT_REACTIVE_HOURS.to_raw(),
    ),
    (
        "EngineeringUnits",
        "KILOWATT_HOURS_REACTIVE",
        U::KILOWATT_REACTIVE_HOURS.to_raw(),
    ),
    (
        "EngineeringUnits",
        "MEGAWATT_HOURS_REACTIVE",
        U::MEGAWATT_REACTIVE_HOURS.to_raw(),
    ),
    (
        "EngineeringUnits",
        "VOLT_AMPERE_HOURS_REACTIVE",
        U::VOLT_AMPERE_REACTIVE_HOURS.to_raw(),
    ),
    (
        "EngineeringUnits",
        "KILOVOLT_AMPERE_HOURS_REACTIVE",
        U::KILOVOLT_AMPERE_REACTIVE_HOURS.to_raw(),
    ),
    (
        "EngineeringUnits",
        "MEGAVOLT_AMPERE_HOURS_REACTIVE",
        U::MEGAVOLT_AMPERE_REACTIVE_HOURS.to_raw(),
    ),
];

/// The name `enumeration` gives `value` now.
fn current_name(enumeration: &str, value: u32) -> Option<&'static str> {
    match enumeration {
        "PropertyIdentifier" => P::from_raw(value).name(),
        "NetworkPortCommand" => NetworkPortCommand::from_raw(value).name(),
        "EngineeringUnits" => U::from_raw(value).name(),
        _ => None,
    }
}

/// The new name, in kebab case, when `typed` is an old name of
/// `enumeration`'s in any common spelling.
pub(super) fn now_called(enumeration: &str, typed: &str) -> Option<String> {
    let typed = folded(typed);
    RENAMED
        .iter()
        .find(|(of, old, _)| *of == enumeration && folded(old) == typed)
        .and_then(|&(of, _, value)| current_name(of, value))
        .map(crate::label::kebab)
}

#[cfg(test)]
#[path = "renamed_tests.rs"]
mod tests;
