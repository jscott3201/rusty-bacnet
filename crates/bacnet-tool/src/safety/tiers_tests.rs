//! The tier table is pinned (#2973): every named object type against every
//! named property identifier, and the vendor and unnamed values, are checked
//! against the lists below, written out by name, for the tier and for
//! whether the object type decides it. A change to the table that doesn't
//! change these lists fails; so does a new property identifier or object
//! type that would reach T1, or T3, without being listed here.

use bacnet_types::enums::{ObjectType, PropertyIdentifier};

use super::{Reach, by_type, reach, redirects};
use crate::safety::Tier;

/// T1 with no priority on every object type.
const T1_ANY: &[&str] = &["DESCRIPTION", "LOCATION", "UNITS"];

/// The output types, whose state texts are not plain.
const OUTPUTS: &[&str] = &["BINARY_OUTPUT", "MULTI_STATE_OUTPUT"];

/// T1 with no priority on every object type but these.
const T1_EXCEPT: &[(&str, &[&str])] = &[
    ("OBJECT_NAME", &["DEVICE"]),
    ("ACTIVE_TEXT", OUTPUTS),
    ("INACTIVE_TEXT", OUTPUTS),
    ("STATE_TEXT", OUTPUTS),
];

/// The object types whose Present_Value is T1 with no priority.
const T1_PRESENT_VALUE: &[&str] = &[
    "ANALOG_INPUT",
    "ANALOG_OUTPUT",
    "ANALOG_VALUE",
    "BINARY_INPUT",
    "BINARY_OUTPUT",
    "BINARY_VALUE",
    "MULTI_STATE_INPUT",
    "MULTI_STATE_OUTPUT",
    "MULTI_STATE_VALUE",
    "BITSTRING_VALUE",
    "CHARACTERSTRING_VALUE",
    "DATEPATTERN_VALUE",
    "DATE_VALUE",
    "DATETIMEPATTERN_VALUE",
    "DATETIME_VALUE",
    "INTEGER_VALUE",
    "LARGE_ANALOG_VALUE",
    "OCTETSTRING_VALUE",
    "POSITIVE_INTEGER_VALUE",
    "TIMEPATTERN_VALUE",
    "TIME_VALUE",
];

/// The strongest group: never sent over MCP.
const PERSON_ONLY: &[(&str, &str)] = &[
    ("COMMAND", "PRESENT_VALUE"),
    ("PROGRAM", "PROGRAM_CHANGE"),
    ("NETWORK_PORT", "COMMAND"),
];

/// T3 on one object type only.
const T3_ON: &[(&str, &str)] = &[
    ("COMMAND", "ACTION"),
    ("LOOP", "ACTION"),
    ("SCHEDULE", "PRESENT_VALUE"),
    ("TIMER", "PRESENT_VALUE"),
    ("CHANNEL", "PRESENT_VALUE"),
    ("STAGING", "PRESENT_VALUE"),
    ("LOAD_CONTROL", "REQUESTED_SHED_LEVEL"),
    ("LOAD_CONTROL", "START_TIME"),
    ("LOAD_CONTROL", "SHED_DURATION"),
    ("PROGRAM", "PROGRAM_LOCATION"),
    ("FILE", "FILE_SIZE"),
    ("EVENT_ENROLLMENT", "OBJECT_PROPERTY_REFERENCE"),
    ("DEVICE", "OBJECT_IDENTIFIER"),
    ("DEVICE", "ALIGN_INTERVALS"),
    ("DEVICE", "INTERVAL_OFFSET"),
    ("AUDIT_LOG", "ENABLE"),
    ("AUDIT_LOG", "RECORD_COUNT"),
    ("AUDIT_LOG", "BUFFER_SIZE"),
];

/// T3 on every object type.
const T3_ANY: &[&str] = &[
    "PRIORITY_ARRAY",
    "PRIORITY_FOR_WRITING",
    "LIST_OF_OBJECT_PROPERTY_REFERENCES",
    "MANIPULATED_VARIABLE_REFERENCE",
    "CONTROLLED_VARIABLE_REFERENCE",
    "SETPOINT_REFERENCE",
    "WEEKLY_SCHEDULE",
    "EXCEPTION_SCHEDULE",
    "SCHEDULE_DEFAULT",
    "EFFECTIVE_PERIOD",
    "DATE_LIST",
    "TIMER_RUNNING",
    "TIMER_STATE",
    "STATE_CHANGE_VALUES",
    "CHANNEL_NUMBER",
    "CONTROL_GROUPS",
    "TARGET_REFERENCES",
    "STAGES",
    "LIGHTING_COMMAND",
    "LIGHTING_COMMAND_DEFAULT_PRIORITY",
    "EVENT_ENABLE",
    "EVENT_DETECTION_ENABLE",
    "EVENT_ALGORITHM_INHIBIT",
    "EVENT_ALGORITHM_INHIBIT_REF",
    "LIMIT_ENABLE",
    "HIGH_LIMIT",
    "LOW_LIMIT",
    "DEADBAND",
    "TIME_DELAY",
    "TIME_DELAY_NORMAL",
    "NOTIFICATION_CLASS",
    "NOTIFY_TYPE",
    "ALARM_VALUE",
    "ALARM_VALUES",
    "FAULT_VALUES",
    "FAULT_HIGH_LIMIT",
    "FAULT_LOW_LIMIT",
    "FAULT_PARAMETERS",
    "EVENT_PARAMETERS",
    "RELIABILITY_EVALUATION_INHIBIT",
    "LIFE_SAFETY_ALARM_VALUES",
    "ACCESS_ALARM_EVENTS",
    "ERROR_LIMIT",
    "LOW_DIFF_LIMIT",
    "MASKED_ALARM_VALUES",
    "ACK_REQUIRED",
    "PRIORITY",
    "RECIPIENT_LIST",
    "SUBSCRIBED_RECIPIENTS",
    "PROCESS_IDENTIFIER_FILTER",
    "PORT_FILTER",
    "LOCAL_FORWARDING_ONLY",
    "RESTART_NOTIFICATION_RECIPIENTS",
    "COVU_RECIPIENTS",
    "AUDIT_NOTIFICATION_RECIPIENT",
    "APDU_TIMEOUT",
    "APDU_SEGMENT_TIMEOUT",
    "NUMBER_OF_APDU_RETRIES",
    "MAX_APDU_LENGTH_ACCEPTED",
    "MAX_SEGMENTS_ACCEPTED",
    "SEGMENTATION_SUPPORTED",
    "MAX_MANAGER",
    "MAX_INFO_FRAMES",
    "DEVICE_ADDRESS_BINDING",
    "SUBORDINATE_PROXY_ENABLE",
    "AUTO_SUBORDINATE_DISCOVERY",
    "MANUAL_SUBORDINATE_ADDRESS_BINDING",
    "SUBORDINATE_ADDRESS_BINDING",
    "COVU_PERIOD",
    "DEVICE_ADDRESS_PROXY_TABLE",
    "MAX_PROXIED_I_AMS_PER_SECOND",
    "BASE_DEVICE_SECURITY_POLICY",
    "NETWORK_ACCESS_SECURITY_POLICIES",
    "AUTHORIZATION_SERVER",
    "AUTHORIZATION_POLICY",
    "AUTHORIZATION_GROUPS",
    "AUTHORIZATION_SCOPE",
    "AUTHORIZATION_CACHE",
    "AUTHORIZATION_STATUS",
    "LOCAL_DATE",
    "LOCAL_TIME",
    "UTC_OFFSET",
    "DAYLIGHT_SAVINGS_STATUS",
    "TIME_SYNCHRONIZATION_RECIPIENTS",
    "UTC_TIME_SYNCHRONIZATION_RECIPIENTS",
    "TIME_SYNCHRONIZATION_INTERVAL",
    "AUDIT_LEVEL",
    "AUDITABLE_OPERATIONS",
    "AUDIT_PRIORITY_FILTER",
    "MONITORED_OBJECTS",
];

/// Object types whose every setting off the allow-list is T3.
const T3_TYPES: &[&str] = &[
    "ACCESS_DOOR",
    "ACCESS_POINT",
    "ACCESS_ZONE",
    "ACCESS_USER",
    "ACCESS_RIGHTS",
    "ACCESS_CREDENTIAL",
    "CREDENTIAL_DATA_INPUT",
    "LIFE_SAFETY_POINT",
    "LIFE_SAFETY_ZONE",
    "ELEVATOR_GROUP",
    "LIFT",
    "ESCALATOR",
    "NETWORK_PORT",
];

/// What the lists above say a write with no priority to `property` of
/// `object_type` reaches: (tier, person only, whether the object type
/// decides it).
fn expected(object_type: ObjectType, property: PropertyIdentifier) -> (Tier, bool, bool) {
    let ty = object_type.name().unwrap_or("");
    let prop = property.name().unwrap_or("");
    if PERSON_ONLY.contains(&(ty, prop)) {
        return (Tier::T3, true, true);
    }
    if T3_ON.contains(&(ty, prop)) {
        return (Tier::T3, false, true);
    }
    if T3_ANY.contains(&prop) {
        return (Tier::T3, false, false);
    }
    if T1_ANY.contains(&prop) {
        return (Tier::T1, false, false);
    }
    let except = T1_EXCEPT.iter().find(|(listed, _)| *listed == prop);
    let present_value = property == PropertyIdentifier::PRESENT_VALUE;
    let plain = except.is_some_and(|(_, not)| !not.contains(&ty))
        || (present_value && T1_PRESENT_VALUE.contains(&ty));
    if plain {
        return (Tier::T1, false, true);
    }
    if T3_TYPES.contains(&ty) {
        return (Tier::T3, false, true);
    }
    // Plain on other object types: which one it is on decides.
    (Tier::T2, false, except.is_some() || present_value)
}

fn check(object_type: ObjectType, property: PropertyIdentifier) {
    let got = reach(object_type, property);
    let (tier, person_only, typed) = expected(object_type, property);
    assert_eq!(
        (
            got.tier(),
            got.person_only().is_some(),
            by_type(object_type, property)
        ),
        (tier, person_only, typed),
        "{object_type:?} {property:?}: {got:?}"
    );
    // The named group, and only it, holds its tier at any priority.
    assert_eq!(
        got.commanding(),
        tier == Tier::T3,
        "{object_type:?} {property:?}"
    );
    // Every raised write says why; a plain one has nothing to say.
    match got.why() {
        Some(why) => assert!(tier > Tier::T1 && !why.is_empty(), "{why}"),
        None => assert_eq!(tier, Tier::T1, "{object_type:?} {property:?}"),
    }
}

/// An object type and a property identifier the standard hasn't named, below
/// the vendor ranges: the first raw value without a name.
fn unnamed() -> (ObjectType, PropertyIdentifier) {
    let ty = (0..128)
        .map(ObjectType::from_raw)
        .find(|t| t.name().is_none())
        .expect("an unnamed standard object type");
    let prop = (0..512)
        .map(PropertyIdentifier::from_raw)
        .find(|p| p.name().is_none())
        .expect("an unnamed standard property");
    (ty, prop)
}

#[test]
fn every_named_type_and_property_is_pinned() {
    for &(_, object_type) in ObjectType::ALL_NAMED {
        for &(_, property) in PropertyIdentifier::ALL_NAMED {
            check(object_type, property);
        }
    }
}

/// How many names the sweep above has had a tier decided for (#2973;
/// names through revision 30 since #2848). bacnet-types naming more fails
/// this until each new one's tier is decided here: a name nobody listed
/// is T2, which can be too low for a property that commands, redirects or
/// changes security.
#[test]
fn the_sweep_has_decided_every_name() {
    assert_eq!(
        ObjectType::ALL_NAMED.len(),
        65,
        "decide the new object types' tiers"
    );
    assert_eq!(
        PropertyIdentifier::ALL_NAMED.len(),
        523,
        "decide the new property identifiers' tiers"
    );
}

#[test]
fn vendor_and_unnamed_values_never_reach_t1() {
    let (unnamed_type, unnamed_property) = unnamed();
    let vendor_types = [
        ObjectType::from_raw(128),
        ObjectType::from_raw(1023),
        unnamed_type,
    ];
    let vendor_properties = [
        PropertyIdentifier::from_raw(512),
        PropertyIdentifier::from_raw(4_194_303),
        unnamed_property,
    ];
    for &(_, object_type) in ObjectType::ALL_NAMED {
        for property in vendor_properties {
            check(object_type, property);
            assert_ne!(reach(object_type, property).tier(), Tier::T1);
        }
    }
    for object_type in vendor_types {
        for &(_, property) in PropertyIdentifier::ALL_NAMED {
            check(object_type, property);
        }
        // A vendor object's Present_Value is no plain value.
        assert_eq!(
            reach(object_type, PropertyIdentifier::PRESENT_VALUE).tier(),
            Tier::T2
        );
    }
}

#[test]
fn every_listed_name_is_a_name() {
    let property = |name: &str| name.parse::<PropertyIdentifier>().is_ok();
    let object_type = |name: &str| name.parse::<ObjectType>().is_ok();
    for name in T1_ANY.iter().chain(T3_ANY) {
        assert!(property(name), "{name}");
    }
    for (name, types) in T1_EXCEPT {
        assert!(property(name), "{name}");
        for ty in *types {
            assert!(object_type(ty), "{ty}");
        }
    }
    for name in T1_PRESENT_VALUE.iter().chain(T3_TYPES) {
        assert!(object_type(name), "{name}");
    }
    for (ty, prop) in PERSON_ONLY.iter().chain(T3_ON) {
        assert!(object_type(ty) && property(prop), "{ty} {prop}");
    }
}

#[test]
fn the_strongest_group_is_three_targets() {
    let person_only: Vec<(ObjectType, PropertyIdentifier)> = ObjectType::ALL_NAMED
        .iter()
        .flat_map(|&(_, t)| {
            PropertyIdentifier::ALL_NAMED
                .iter()
                .map(move |&(_, p)| (t, p))
        })
        .filter(|&(t, p)| reach(t, p).person_only().is_some())
        .collect();
    assert_eq!(
        person_only,
        [
            (ObjectType::COMMAND, PropertyIdentifier::PRESENT_VALUE),
            (ObjectType::PROGRAM, PropertyIdentifier::PROGRAM_CHANGE),
            (ObjectType::NETWORK_PORT, PropertyIdentifier::COMMAND),
        ]
    );
}

#[test]
fn the_cases_the_issue_names() {
    use ObjectType as O;
    use PropertyIdentifier as P;
    // A Command object's Present_Value runs an action list.
    assert!(matches!(
        reach(O::COMMAND, P::PRESENT_VALUE),
        Reach::PersonOnly(_)
    ));
    // An alarm limit is not T1.
    assert_eq!(reach(O::ANALOG_VALUE, P::HIGH_LIMIT).tier(), Tier::T3);
    // A plain value stays T1, as do names.
    assert_eq!(reach(O::ANALOG_VALUE, P::PRESENT_VALUE), Reach::Plain);
    assert_eq!(reach(O::ACCESS_DOOR, P::DESCRIPTION), Reach::Plain);
    // Out_Of_Service keeps at least T2, with its own reason.
    let oos = reach(O::ANALOG_INPUT, P::OUT_OF_SERVICE);
    assert_eq!(oos.tier(), Tier::T2);
    assert!(oos.why().unwrap().contains("Out_Of_Service"), "{oos:?}");
    assert_eq!(reach(O::ACCESS_DOOR, P::OUT_OF_SERVICE).tier(), Tier::T3);
}

/// The review's narrower allow-list and additions (#2973).
#[test]
fn the_reviewed_cases() {
    use ObjectType as O;
    use PropertyIdentifier as P;
    // Peers find a device by its name; other objects' names stay plain.
    assert_eq!(reach(O::DEVICE, P::OBJECT_NAME).tier(), Tier::T2);
    assert_eq!(reach(O::ANALOG_VALUE, P::OBJECT_NAME), Reach::Plain);
    // An output's state texts name the state being commanded.
    assert_eq!(reach(O::BINARY_OUTPUT, P::ACTIVE_TEXT).tier(), Tier::T2);
    assert_eq!(reach(O::MULTI_STATE_OUTPUT, P::STATE_TEXT).tier(), Tier::T2);
    assert_eq!(reach(O::BINARY_VALUE, P::ACTIVE_TEXT), Reach::Plain);
    // A large COV increment silences change reporting; units stay plain.
    assert_eq!(reach(O::ANALOG_INPUT, P::COV_INCREMENT).tier(), Tier::T2);
    assert_eq!(
        reach(O::ANALOG_INPUT, P::CLIENT_COV_INCREMENT).tier(),
        Tier::T2
    );
    assert_eq!(reach(O::ANALOG_INPUT, P::UNITS), Reach::Plain);
    // Additions to the named group.
    for (ty, prop) in [
        (O::AUDIT_LOG, P::RECORD_COUNT),
        (O::AUDIT_LOG, P::BUFFER_SIZE),
        (O::FILE, P::FILE_SIZE),
        (O::STAGING, P::PRESENT_VALUE),
        (O::ANALOG_OUTPUT, P::PRIORITY_ARRAY),
    ] {
        assert!(reach(ty, prop).commanding(), "{ty:?} {prop:?}");
    }
    // Whether the object type decides: a plan grant names properties.
    assert!(by_type(O::LIFE_SAFETY_POINT, P::OUT_OF_SERVICE));
    assert!(by_type(O::AUDIT_LOG, P::ENABLE));
    assert!(by_type(O::SCHEDULE, P::PRESENT_VALUE));
    assert!(by_type(O::ACCUMULATOR, P::PRESENT_VALUE));
    assert!(!by_type(O::ANALOG_VALUE, P::OUT_OF_SERVICE));
    assert!(!by_type(O::ANALOG_VALUE, P::HIGH_LIMIT));
    assert!(!by_type(O::ACCESS_DOOR, P::EVENT_ENABLE));
}

/// The properties whose value is itself a priority, an address or a place
/// the device writes or reports to, or what an object writes to its
/// references at its own priority (#2973), pinned: on every named object
/// type each is in the named group, and nothing else is in the set. A
/// Loop's Action, which only sets the loop's direction, isn't.
#[test]
fn the_redirecting_set_is_pinned() {
    use ObjectType as O;
    use PropertyIdentifier as P;
    const ANY: &[PropertyIdentifier] = &[
        P::PRIORITY_FOR_WRITING,
        P::LIGHTING_COMMAND_DEFAULT_PRIORITY,
        P::LIGHTING_COMMAND,
        P::PRIORITY_ARRAY,
        P::LIST_OF_OBJECT_PROPERTY_REFERENCES,
        P::MANIPULATED_VARIABLE_REFERENCE,
        P::CONTROLLED_VARIABLE_REFERENCE,
        P::SETPOINT_REFERENCE,
        P::TARGET_REFERENCES,
        P::WEEKLY_SCHEDULE,
        P::EXCEPTION_SCHEDULE,
        P::SCHEDULE_DEFAULT,
        P::EFFECTIVE_PERIOD,
        P::DATE_LIST,
        P::TIMER_STATE,
        P::TIMER_RUNNING,
        P::STAGES,
        P::RECIPIENT_LIST,
        P::SUBSCRIBED_RECIPIENTS,
        P::RESTART_NOTIFICATION_RECIPIENTS,
        P::COVU_RECIPIENTS,
        P::AUDIT_NOTIFICATION_RECIPIENT,
        P::TIME_SYNCHRONIZATION_RECIPIENTS,
        P::UTC_TIME_SYNCHRONIZATION_RECIPIENTS,
        P::DEVICE_ADDRESS_BINDING,
        P::MANUAL_SUBORDINATE_ADDRESS_BINDING,
        P::SUBORDINATE_ADDRESS_BINDING,
        P::DEVICE_ADDRESS_PROXY_TABLE,
        P::AUTHORIZATION_SERVER,
    ];
    for &(_, ty) in ObjectType::ALL_NAMED {
        for &(_, prop) in PropertyIdentifier::ALL_NAMED {
            let listed = ANY.contains(&prop) || (ty == O::COMMAND && prop == P::ACTION);
            let why = redirects(ty, prop);
            assert_eq!(why.is_some(), listed, "{ty:?} {prop:?}");
            if listed {
                assert!(reach(ty, prop).commanding(), "{ty:?} {prop:?}");
                assert!(why.unwrap().contains("priority"), "{why:?}");
            }
        }
    }
    assert!(redirects(O::LOOP, P::ACTION).is_none());
    assert!(redirects(O::ANALOG_VALUE, P::HIGH_LIMIT).is_none());
}

/// Every entry for a person only is bound to object types (#2973), so an
/// MCP plan grant, which names properties, never covers one through the
/// type-bound rule either, besides its own check
/// (`PlanGrant::covers`).
#[test]
fn every_person_only_entry_is_type_bound() {
    let mut found = 0;
    for &(_, ty) in ObjectType::ALL_NAMED {
        for &(_, prop) in PropertyIdentifier::ALL_NAMED {
            if reach(ty, prop).person_only().is_some() {
                assert!(by_type(ty, prop), "{ty:?} {prop:?}");
                found += 1;
            }
        }
    }
    assert_eq!(found, 3, "Command, Program and Network Port");
}
