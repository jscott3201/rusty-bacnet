//! Service choice assignments in ASHRAE 135-2024, Clauses 21.2 and 21.3,
//! and the `BACnetServicesSupported` bits of 135-2020, Clause 21, with
//! Addendum cp's auth-request. Keep expected wire numbers and names
//! independent of the enum declarations.

use super::{ConfirmedServiceChoice, ServiceClass, ServiceSupported, UnconfirmedServiceChoice};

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

const BITS: [(u8, &str); 47] = [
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
    (21, "VT_OPEN"),
    (22, "VT_CLOSE"),
    (23, "VT_DATA"),
    (26, "I_AM"),
    (27, "I_HAVE"),
    (28, "UNCONFIRMED_COV_NOTIFICATION"),
    (29, "UNCONFIRMED_EVENT_NOTIFICATION"),
    (30, "UNCONFIRMED_PRIVATE_TRANSFER"),
    (31, "UNCONFIRMED_TEXT_MESSAGE"),
    (32, "TIME_SYNCHRONIZATION"),
    (33, "WHO_HAS"),
    (34, "WHO_IS"),
    (35, "READ_RANGE"),
    (36, "UTC_TIME_SYNCHRONIZATION"),
    (37, "LIFE_SAFETY_OPERATION"),
    (38, "SUBSCRIBE_COV_PROPERTY"),
    (39, "GET_EVENT_INFORMATION"),
    (40, "WRITE_GROUP"),
    (41, "SUBSCRIBE_COV_PROPERTY_MULTIPLE"),
    (42, "CONFIRMED_COV_NOTIFICATION_MULTIPLE"),
    (43, "UNCONFIRMED_COV_NOTIFICATION_MULTIPLE"),
    (44, "CONFIRMED_AUDIT_NOTIFICATION"),
    (45, "AUDIT_LOG_QUERY"),
    (46, "UNCONFIRMED_AUDIT_NOTIFICATION"),
    (47, "WHO_AM_I"),
    (48, "YOU_ARE"),
    (49, "AUTH_REQUEST"),
];

// 135-2020 lists these as former bits: 13 went in revision 12, 24 and 25
// in revision 11.
const REMOVED_BITS: [(u8, &str); 3] = [
    (13, "READ_PROPERTY_CONDITIONAL"),
    (24, "AUTHENTICATE"),
    (25, "REQUEST_KEY"),
];

// The bit each choice sets. Confirmed choices 0 to 25 keep their numbers;
// the later confirmed services and every unconfirmed one take other bits.
const CONFIRMED_BITS: [(u8, u8); 35] = [
    (0, 0),
    (1, 1),
    (2, 2),
    (3, 3),
    (4, 4),
    (5, 5),
    (6, 6),
    (7, 7),
    (8, 8),
    (9, 9),
    (10, 10),
    (11, 11),
    (12, 12),
    (13, 13),
    (14, 14),
    (15, 15),
    (16, 16),
    (17, 17),
    (18, 18),
    (19, 19),
    (20, 20),
    (21, 21),
    (22, 22),
    (23, 23),
    (24, 24),
    (25, 25),
    (26, 35),
    (27, 37),
    (28, 38),
    (29, 39),
    (30, 41),
    (31, 42),
    (32, 44),
    (33, 45),
    (34, 49),
];

const UNCONFIRMED_BITS: [(u8, u8); 15] = [
    (0, 26),
    (1, 27),
    (2, 28),
    (3, 29),
    (4, 30),
    (5, 31),
    (6, 32),
    (7, 33),
    (8, 34),
    (9, 36),
    (10, 40),
    (11, 43),
    (12, 46),
    (13, 47),
    (14, 48),
];

/// The expected name of `code` in a fixture table.
fn named(table: &[(u8, &'static str)], code: u8) -> Option<&'static str> {
    table
        .iter()
        .find(|(value, _)| *value == code)
        .map(|(_, name)| *name)
}

/// The expected bit of choice `code` in a mapping fixture.
fn bit_of(table: &[(u8, u8)], code: u8) -> Option<u8> {
    table
        .iter()
        .find(|(choice, _)| *choice == code)
        .map(|(_, bit)| *bit)
}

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

#[test]
fn service_bit_names() {
    assert_eq!(
        ServiceSupported::ALL_NAMED.len(),
        BITS.len() + REMOVED_BITS.len()
    );
    for code in 0..=u8::MAX {
        let expected = named(&BITS, code).or(named(&REMOVED_BITS, code));
        let bit = ServiceSupported::from_raw(code);
        assert_eq!(bit.name(), expected, "bit {code}");
        assert_eq!(bit.to_string(), expected.unwrap_or(&code.to_string()));
        if let Some(name) = expected {
            assert_eq!(name.parse::<ServiceSupported>(), Ok(bit), "bit {code}");
        }
    }
    // A removed bit reads revision 22, as every value an older edition had
    // does, so naming it leaves each claim's string as long as it was.
    for (code, _) in REMOVED_BITS {
        assert_eq!(ServiceSupported::from_raw(code).introduced_in(), Some(22));
    }
}

#[test]
fn service_choice_bits() {
    for code in 0..=u8::MAX {
        let confirmed =
            ServiceSupported::from_confirmed_choice(ConfirmedServiceChoice::from_raw(code));
        assert_eq!(
            confirmed.map(ServiceSupported::to_raw),
            bit_of(&CONFIRMED_BITS, code),
            "confirmed choice {code}"
        );
        let unconfirmed =
            ServiceSupported::from_unconfirmed_choice(UnconfirmedServiceChoice::from_raw(code));
        assert_eq!(
            unconfirmed.map(ServiceSupported::to_raw),
            bit_of(&UNCONFIRMED_BITS, code),
            "unconfirmed choice {code}"
        );
    }
    // Every named choice sets the bit of its own name, and each named bit
    // belongs to exactly one choice of one class.
    assert_eq!(CONFIRMED_BITS.len(), CONFIRMED.len() + HISTORICAL.len());
    assert_eq!(UNCONFIRMED_BITS.len(), UNCONFIRMED.len());
    let confirmed = |choice| named(&CONFIRMED, choice).or(named(&HISTORICAL, choice));
    let pairs = CONFIRMED_BITS
        .iter()
        .map(|&(choice, bit)| (confirmed(choice), bit))
        .chain(
            UNCONFIRMED_BITS
                .iter()
                .map(|&(choice, bit)| (named(&UNCONFIRMED, choice), bit)),
        );
    let mut reached = [0u8; 256];
    for (choice, bit) in pairs {
        let bit_name = named(&BITS, bit).or(named(&REMOVED_BITS, bit));
        assert!(choice.is_some(), "bit {bit}: its choice has no name");
        assert_eq!(choice, bit_name, "bit {bit}");
        reached[usize::from(bit)] += 1;
    }
    for (bit, _) in BITS.iter().chain(&REMOVED_BITS) {
        assert_eq!(reached[usize::from(*bit)], 1, "bit {bit}");
    }
}
