//! The members renamed to the newest published names (#2848): each keeps
//! its value and revision, prints and parses under the new name, and no
//! longer parses under the old one.

use super::*;

macro_rules! renamed {
    ($ty:ident { $($value:literal: $old:literal => $new:ident),* $(,)? }) => {
        $(
            let value = $ty::$new;
            assert_eq!(value.to_raw(), $value, stringify!($new));
            assert_eq!(value.introduced_in(), Some(22), stringify!($new));
            assert_eq!(value.to_string(), stringify!($new));
            let kebab = stringify!($new).to_ascii_lowercase().replace('_', "-");
            assert_eq!(kebab.parse::<$ty>(), Ok(value), "{kebab}");
            assert_eq!(stringify!($new).parse::<$ty>(), Ok(value));
            let old_kebab = $old.to_ascii_lowercase().replace('_', "-");
            for old in [$old, old_kebab.as_str()] {
                assert!(old.parse::<$ty>().is_err(), "{old} still parses");
                assert!(!$ty::ALL_NAMED.iter().any(|(name, _)| *name == $old), "{old}");
            }
        )*
    };
}

/// Addendum 135-2020cn's kelvin, reactive-energy and joules-per-hour names.
#[test]
fn the_units_take_addendum_cn_names() {
    renamed!(EngineeringUnits {
        63: "DEGREES_KELVIN" => KELVIN,
        121: "DELTA_DEGREES_KELVIN" => DELTA_KELVIN,
        127: "JOULES_PER_DEGREE_KELVIN" => JOULES_PER_KELVIN,
        128: "JOULES_PER_KILOGRAM_DEGREE_KELVIN" => JOULES_PER_KILOGRAM_KELVIN,
        141: "WATTS_PER_SQUARE_METER_DEGREE_KELVIN" => WATTS_PER_SQUARE_METER_KELVIN,
        151: "KILOJOULES_PER_DEGREE_KELVIN" => KILOJOULES_PER_KELVIN,
        152: "MEGAJOULES_PER_DEGREE_KELVIN" => MEGAJOULES_PER_KELVIN,
        176: "VOLTS_PER_DEGREE_KELVIN" => VOLTS_PER_KELVIN,
        181: "DEGREES_KELVIN_PER_HOUR" => KELVIN_PER_HOUR,
        182: "DEGREES_KELVIN_PER_MINUTE" => KELVIN_PER_MINUTE,
        189: "WATTS_PER_METER_PER_DEGREE_KELVIN" => WATTS_PER_METER_PER_KELVIN,
        236: "MINUTES_PER_DEGREE_KELVIN" => MINUTES_PER_KELVIN,
        247: "JOULE_PER_HOURS" => JOULES_PER_HOUR,
        203: "WATT_HOURS_REACTIVE" => WATT_REACTIVE_HOURS,
        204: "KILOWATT_HOURS_REACTIVE" => KILOWATT_REACTIVE_HOURS,
        205: "MEGAWATT_HOURS_REACTIVE" => MEGAWATT_REACTIVE_HOURS,
        242: "VOLT_AMPERE_HOURS_REACTIVE" => VOLT_AMPERE_REACTIVE_HOURS,
        243: "KILOVOLT_AMPERE_HOURS_REACTIVE" => KILOVOLT_AMPERE_REACTIVE_HOURS,
        244: "MEGAVOLT_AMPERE_HOURS_REACTIVE" => MEGAVOLT_AMPERE_REACTIVE_HOURS,
    });
    // Addendum cn prints 122 and 123 without marking a change; they keep
    // the 2020 names.
    assert_eq!(EngineeringUnits::from_raw(122), EngineeringUnits::KILOOHMS);
    assert_eq!(EngineeringUnits::from_raw(123), EngineeringUnits::MEGAOHMS);
}

/// Addendum 135-2020ce's MS/TP role term for Network Port command 3.
#[test]
fn the_network_port_command_takes_the_mstp_role_term() {
    renamed!(NetworkPortCommand {
        3: "RESTART_SLAVE_DISCOVERY" => RESTART_SUBORDINATE_DISCOVERY,
    });
}

/// Addendum 135-2020ce's MS/TP role terms for five properties.
#[test]
fn the_mstp_properties_take_the_role_terms() {
    renamed!(PropertyIdentifier {
        64: "MAX_MASTER" => MAX_MANAGER,
        169: "AUTO_SLAVE_DISCOVERY" => AUTO_SUBORDINATE_DISCOVERY,
        170: "MANUAL_SLAVE_ADDRESS_BINDING" => MANUAL_SUBORDINATE_ADDRESS_BINDING,
        171: "SLAVE_ADDRESS_BINDING" => SUBORDINATE_ADDRESS_BINDING,
        172: "SLAVE_PROXY_ENABLE" => SUBORDINATE_PROXY_ENABLE,
    });
}
