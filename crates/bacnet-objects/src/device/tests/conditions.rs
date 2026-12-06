//! The Device rows Table 12-13 requires under a condition count as required
//! exactly while the Device serves them under it (#2959).
use super::*;

/// Whether `property` is listed and, if so, whether it counts as required.
fn listed_required(device: &DeviceObject, property: PropertyIdentifier) -> Option<bool> {
    device
        .property_metadata()
        .iter()
        .find(|row| row.property_identifier == property)
        .map(|row| row.is_required())
}

const LOCAL: [PropertyIdentifier; 2] = [
    PropertyIdentifier::LOCAL_DATE,
    PropertyIdentifier::LOCAL_TIME,
];
const ZONE: [PropertyIdentifier; 2] = [
    PropertyIdentifier::UTC_OFFSET,
    PropertyIdentifier::DAYLIGHT_SAVINGS_STATUS,
];

#[test]
fn a_clock_requires_the_date_and_time_and_utc_synchronization_the_zone() {
    let mut device = make_device();
    for property in LOCAL.into_iter().chain(ZONE) {
        assert_eq!(listed_required(&device, property), None, "{property:?}");
    }
    bind_clock(&mut device, FakeClock::new(clock_frame(12, 0)));
    for property in LOCAL.into_iter().chain(ZONE) {
        assert_eq!(
            listed_required(&device, property),
            Some(true),
            "{property:?}"
        );
    }
    // Without UTCTimeSynchronization the zone rows stay, only permitted.
    let services: Vec<_> = EXECUTED_SERVICES
        .iter()
        .copied()
        .filter(|&service| service != ServiceSupported::UTC_TIME_SYNCHRONIZATION)
        .collect();
    device.set_services_supported(&services);
    for property in LOCAL {
        assert_eq!(
            listed_required(&device, property),
            Some(true),
            "{property:?}"
        );
    }
    for property in ZONE {
        assert_eq!(
            listed_required(&device, property),
            Some(false),
            "{property:?}"
        );
    }
}

#[test]
fn the_cov_lists_are_required_while_their_services_run() {
    let mut device = make_device();
    let single = PropertyIdentifier::ACTIVE_COV_SUBSCRIPTIONS;
    let multiple = PropertyIdentifier::ACTIVE_COV_MULTIPLE_SUBSCRIPTIONS;
    assert_eq!(listed_required(&device, single), Some(true));
    assert_eq!(listed_required(&device, multiple), Some(true));
    device.set_services_supported(&[
        ServiceSupported::READ_PROPERTY,
        ServiceSupported::SUBSCRIBE_COV_PROPERTY,
    ]);
    assert_eq!(listed_required(&device, single), Some(true));
    assert_eq!(listed_required(&device, multiple), None);
    device.set_services_supported(&[ServiceSupported::READ_PROPERTY]);
    assert_eq!(listed_required(&device, single), None);
}

#[test]
fn backup_and_restore_requires_its_rows() {
    let properties = [
        PropertyIdentifier::BACKUP_FAILURE_TIMEOUT,
        PropertyIdentifier::CONFIGURATION_FILES,
        PropertyIdentifier::LAST_RESTORE_TIME,
        PropertyIdentifier::BACKUP_AND_RESTORE_STATE,
    ];
    let plain = make_device();
    let backup = DeviceObject::new(DeviceConfig {
        backup_and_restore: true,
        backup_failure_timeout: 90,
        ..DeviceConfig::default()
    })
    .unwrap();
    for property in properties {
        assert_eq!(listed_required(&plain, property), None, "{property:?}");
        assert_eq!(
            listed_required(&backup, property),
            Some(true),
            "{property:?}"
        );
    }
}
