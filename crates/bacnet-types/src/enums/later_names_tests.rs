//! The values named through revision 30 (#2848): each one's number, name
//! and revision mark, and its name both ways through `Display` and
//! `FromStr`.

use super::*;

macro_rules! pinned {
    ($ty:ident { $($name:ident = $raw:literal => $revision:literal),* $(,)? }) => {
        $(
            let value = $ty::$name;
            assert_eq!(value.to_raw(), $raw, stringify!($name));
            assert_eq!(value.introduced_in(), Some($revision), stringify!($name));
            assert_eq!(value.to_string(), stringify!($name));
            let kebab = stringify!($name).to_ascii_lowercase().replace('_', "-");
            assert_eq!(kebab.parse::<$ty>(), Ok(value), stringify!($name));
        )*
    };
}

#[test]
fn the_units_of_addendum_cn() {
    pinned!(EngineeringUnits {
        NANOGRAMS = 47828 => 26,
        MICROGRAMS = 47829 => 26,
        KELVIN_PER_DAY = 47870 => 26,
        IMPERIAL_GALLONS_PER_HOUR = 47876 => 26,
        IMPERIAL_GALLONS_PER_DAY = 47877 => 26,
        MICROGRAMS_PER_GRAM = 47886 => 26,
        NANOGRAMS_PER_GRAM = 47887 => 26,
        GIGAJOULES = 47925 => 26,
        TERAJOULES = 47926 => 26,
        GIGAWATT_HOURS = 47927 => 26,
        GIGAWATT_REACTIVE_HOURS = 47928 => 26,
    });
    // The two values the addendum skips stay unnamed.
    for raw in [47813, 47957] {
        assert_eq!(EngineeringUnits::from_raw(raw).name(), None);
    }
}

#[test]
fn the_network_port_command_of_addendum_bx() {
    pinned!(NetworkPortCommand {
        RESTART_DEVICE_DISCOVERY = 10 => 27,
    });
    assert_eq!(
        NetworkPortCommand::from_raw(8),
        NetworkPortCommand::GENERATE_CSR_FILE
    );
    assert_eq!(
        NetworkPortCommand::from_raw(9),
        NetworkPortCommand::VALIDATE_CHANGES
    );
}

#[test]
fn the_properties_of_addenda_bx_cj_and_cp() {
    pinned!(PropertyIdentifier {
        DEVICE_ADDRESS_PROXY_ENABLE = 4194338 => 27,
        DEVICE_ADDRESS_PROXY_TABLE = 4194339 => 27,
        DEVICE_ADDRESS_PROXY_TIMEOUT = 4194340 => 27,
        DEFAULT_ON_VALUE = 4194341 => 28,
        LAST_ON_VALUE = 4194342 => 28,
        AUTHORIZATION_CACHE = 4194343 => 29,
        AUTHORIZATION_GROUPS = 4194344 => 29,
        AUTHORIZATION_POLICY = 4194345 => 29,
        AUTHORIZATION_SCOPE = 4194346 => 29,
        AUTHORIZATION_SERVER = 4194347 => 29,
        AUTHORIZATION_STATUS = 4194348 => 29,
        MAX_PROXIED_I_AMS_PER_SECOND = 4194349 => 27,
    });
}

#[test]
fn the_auth_request_service_of_addendum_cp() {
    pinned!(ConfirmedServiceChoice {
        AUTH_REQUEST = 34 => 29,
    });
    pinned!(ServiceSupported {
        AUTH_REQUEST = 49 => 29,
    });
    assert_eq!(
        ServiceSupported::from_confirmed_choice(ConfirmedServiceChoice::AUTH_REQUEST),
        Some(ServiceSupported::AUTH_REQUEST)
    );
}

#[test]
fn the_lighting_values_of_addendum_cj() {
    pinned!(LightingOperation {
        RESTORE_ON = 11 => 28,
        DEFAULT_ON = 12 => 28,
        TOGGLE_RESTORE = 13 => 28,
        TOGGLE_DEFAULT = 14 => 28,
    });
    pinned!(BinaryLightingPV {
        TOGGLE = 6 => 28,
    });
}
