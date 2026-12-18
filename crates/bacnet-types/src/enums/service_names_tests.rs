//! Service choice assignments in ASHRAE 135-2024, Clauses 21.2 and 21.3.
//! Keep expected wire numbers and names independent of the enum declarations.

use super::{ConfirmedServiceChoice, ServiceClass, UnconfirmedServiceChoice};

const CONFIRMED: [(u8, &str); 29] = [
    (0, "ACKNOWLEDGE_ALARM"),
    (1, "CONFIRMED_COV_NOTIFICATION"),
    (2, "CONFIRMED_EVENT_NOTIFICATION"),
    (3, "GET_ALARM_SUMMARY"),
    (4, "GET_ENROLLMENT_SUMMARY"),
    (5, "SUBSCRIBE_COV"),
    (6, "ATOMIC_READ_FILE"),
    (7, "ATOMIC_WRITE_FILE"),
    (8, "ADD_LIST_ELEMENT"),
    (9, "REMOVE_LIST_ELEMENT"),
    (10, "CREATE_OBJECT"),
    (11, "DELETE_OBJECT"),
    (12, "READ_PROPERTY"),
    (14, "READ_PROPERTY_MULTIPLE"),
    (15, "WRITE_PROPERTY"),
    (16, "WRITE_PROPERTY_MULTIPLE"),
    (17, "DEVICE_COMMUNICATION_CONTROL"),
    (18, "CONFIRMED_PRIVATE_TRANSFER"),
    (19, "CONFIRMED_TEXT_MESSAGE"),
    (20, "REINITIALIZE_DEVICE"),
    (26, "READ_RANGE"),
    (27, "LIFE_SAFETY_OPERATION"),
    (28, "SUBSCRIBE_COV_PROPERTY"),
    (29, "GET_EVENT_INFORMATION"),
    (30, "SUBSCRIBE_COV_PROPERTY_MULTIPLE"),
    (31, "CONFIRMED_COV_NOTIFICATION_MULTIPLE"),
    (32, "CONFIRMED_AUDIT_NOTIFICATION"),
    (33, "AUDIT_LOG_QUERY"),
    (34, "AUTH_REQUEST"),
];

// The June 29, 2026 errata (p. 17, item 6) retire the VT entries in Clause 21.
const HISTORICAL: [(u8, &str); 6] = [
    (13, "READ_PROPERTY_CONDITIONAL"),
    (21, "VT_OPEN"),
    (22, "VT_CLOSE"),
    (23, "VT_DATA"),
    (24, "AUTHENTICATE"),
    (25, "REQUEST_KEY"),
];

const UNCONFIRMED: [(u8, &str); 15] = [
    (0, "I_AM"),
    (1, "I_HAVE"),
    (2, "UNCONFIRMED_COV_NOTIFICATION"),
    (3, "UNCONFIRMED_EVENT_NOTIFICATION"),
    (4, "UNCONFIRMED_PRIVATE_TRANSFER"),
    (5, "UNCONFIRMED_TEXT_MESSAGE"),
    (6, "TIME_SYNCHRONIZATION"),
    (7, "WHO_HAS"),
    (8, "WHO_IS"),
    (9, "UTC_TIME_SYNCHRONIZATION"),
    (10, "WRITE_GROUP"),
    (11, "UNCONFIRMED_COV_NOTIFICATION_MULTIPLE"),
    (12, "UNCONFIRMED_AUDIT_NOTIFICATION"),
    (13, "WHO_AM_I"),
    (14, "YOU_ARE"),
];

#[test]
fn confirmed_service_names() {
    assert_eq!(
        ConfirmedServiceChoice::ALL_NAMED.len(),
        CONFIRMED.len() + HISTORICAL.len()
    );
    for code in 0..=u8::MAX {
        let expected = CONFIRMED
            .iter()
            .chain(&HISTORICAL)
            .find(|(choice, _)| *choice == code)
            .map(|(_, name)| *name);
        let choice = ConfirmedServiceChoice::from_raw(code);
        assert_eq!(
            ServiceClass::Confirmed.name(code),
            expected,
            "choice {code}"
        );
        assert_eq!(choice.name(), expected);
        assert_eq!(choice.to_string(), expected.unwrap_or(&code.to_string()));
    }
}

#[test]
fn unconfirmed_service_names() {
    assert_eq!(UnconfirmedServiceChoice::ALL_NAMED.len(), UNCONFIRMED.len());
    for code in 0..=u8::MAX {
        let expected = UNCONFIRMED
            .iter()
            .find(|(choice, _)| *choice == code)
            .map(|(_, name)| *name);
        let choice = UnconfirmedServiceChoice::from_raw(code);
        assert_eq!(
            ServiceClass::Unconfirmed.name(code),
            expected,
            "choice {code}"
        );
        assert_eq!(choice.name(), expected);
        assert_eq!(choice.to_string(), expected.unwrap_or(&code.to_string()));
    }
}
