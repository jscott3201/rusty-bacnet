//! The tier of a write by what it reaches (#2973). A write that carries no
//! priority (to a property that isn't commandable, or to Present_Value of
//! an object with no priority array) used to be T1 whatever it reached
//! (bar Out_Of_Service), so a Command object's Present_Value, a Schedule's
//! contents or an alarm limit went out on the one Enter, or the one client
//! confirmation, a setpoint takes. Now it is raised unless listed:
//!
//! - a short allow-list (`PLAIN`) stays T1: the Present_Value of the input,
//!   output and value object types, names (bar the Device's) and other
//!   text (bar an output's state texts), and units;
//! - a named group with a commanding or safety effect (`COMMANDING`, and
//!   every setting of the object types in `SAFETY_TYPES`) is T3; its
//!   strongest members ([`Reach::PersonOnly`]) are for a person only, and
//!   the MCP server never sends them;
//! - anything else is T2, including every property identifier and object
//!   type nobody listed.
//!
//! The table is a floor at any priority: a write with a priority (a
//! commandable Present_Value) takes the stronger of its priority's tier
//! and the table's (`plan::gate`), so a device that shows a Priority_Array
//! for a property never lowers its tier. A plain value at 9 to 16 stays
//! T1. The lists are pinned by `tiers_tests.rs`: a change to them is a
//! safety change.
//!
//! `REDIRECTING` names the properties whose value is itself a priority or
//! a place the device writes or reports to; an MCP plan grant never covers
//! them ([`redirects`]).

use bacnet_types::enums::{ObjectType, PropertyIdentifier};

use super::Tier;

use ObjectType as O;
use On::{Any, Except, Only};
use PropertyIdentifier as P;
use Reach::{Commanding, PersonOnly};

/// What a write reaches, as the tiers see it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reach {
    /// On the allow-list: a plain value, most names and other text, or units.
    /// T1 in the table, so a priority decides.
    Plain,
    /// Neither on the allow-list nor in the named group: T2 at any
    /// priority, and why.
    Unlisted(&'static str),
    /// In the named group with a commanding or safety effect: T3 at any
    /// priority, and why.
    Commanding(&'static str),
    /// The strongest of that group: T3 for a person in the TUI, never
    /// sent by an agent over MCP; and why.
    PersonOnly(&'static str),
}

impl Reach {
    /// The table's tier: a write's tier with no priority, and its floor at
    /// any priority.
    pub fn tier(self) -> Tier {
        match self {
            Self::Plain => Tier::T1,
            Self::Unlisted(_) => Tier::T2,
            Self::Commanding(_) | Self::PersonOnly(_) => Tier::T3,
        }
    }

    /// Why it is above T1; `None` for a plain write.
    pub fn why(self) -> Option<&'static str> {
        match self {
            Self::Plain => None,
            Self::Unlisted(why) | Self::Commanding(why) | Self::PersonOnly(why) => Some(why),
        }
    }

    /// Whether it is in the named group: T3 at any priority, with its own
    /// reason.
    pub fn commanding(self) -> bool {
        matches!(self, Self::Commanding(_) | Self::PersonOnly(_))
    }

    /// Why an agent may not send it, for the strongest group.
    pub fn person_only(self) -> Option<&'static str> {
        match self {
            Self::PersonOnly(why) => Some(why),
            _ => None,
        }
    }
}

/// What a write to `property` of an object of `object_type` reaches: the
/// named group first, then the allow-list, then the object types whose
/// every setting has a safety effect; T2 for the rest.
pub fn reach(object_type: ObjectType, property: PropertyIdentifier) -> Reach {
    decide(object_type, property).0
}

/// Whether the tier of a write to `property` of an object of
/// `object_type` comes from the object type, not the property alone: its
/// entry in the named group or the allow-list is for some object types
/// only, the object type is one whose every setting has a safety effect,
/// or the allow-list takes the property on other object types only. A
/// property's name doesn't say which object it is on, so an MCP plan
/// grant, which names properties, covers such a write only when it is
/// plain (#2973).
pub fn by_type(object_type: ObjectType, property: PropertyIdentifier) -> bool {
    decide(object_type, property).1
}

/// Why an MCP plan grant never covers a write to `property` of an object
/// of `object_type`, when its value is itself a priority, an address or a
/// place the device writes or reports to, or what an object writes to its
/// references at its own priority: a plan bounds the devices and
/// priorities an agent writes, not the ones such a value names or the
/// object then writes at (#2973). `None` for any other property.
pub fn redirects(object_type: ObjectType, property: PropertyIdentifier) -> Option<&'static str> {
    REDIRECTING
        .iter()
        .any(|(on, listed)| *listed == property && on.applies(object_type))
        .then_some(REDIRECT)
}

/// [`reach`], and [`by_type`].
fn decide(object_type: ObjectType, property: PropertyIdentifier) -> (Reach, bool) {
    if let Some((on, _, reach)) = COMMANDING
        .iter()
        .find(|(on, listed, _)| *listed == property && on.applies(object_type))
    {
        return (*reach, on.by_type());
    }
    if let Some((on, _)) = PLAIN
        .iter()
        .find(|(on, listed)| *listed == property && on.applies(object_type))
    {
        return (Reach::Plain, on.by_type());
    }
    if let Some((_, why)) = SAFETY_TYPES
        .iter()
        .find(|(listed, _)| *listed == object_type)
    {
        return (Reach::Commanding(why), true);
    }
    let why = RAISED
        .iter()
        .find(|(listed, _)| *listed == property)
        .map_or(UNLISTED, |(_, why)| *why);
    // Plain, but on other object types only.
    let elsewhere = PLAIN.iter().any(|(_, listed)| *listed == property);
    (Reach::Unlisted(why), elsewhere)
}

/// Which object types an entry applies to.
#[derive(Debug, Clone, Copy)]
enum On {
    /// Every object type that has the property.
    Any,
    /// These only.
    Only(&'static [ObjectType]),
    /// Every one but these.
    Except(&'static [ObjectType]),
}

impl On {
    /// Whether the entry applies to an object of `object_type`.
    fn applies(self, object_type: ObjectType) -> bool {
        match self {
            Self::Any => true,
            Self::Only(types) => types.contains(&object_type),
            Self::Except(types) => !types.contains(&object_type),
        }
    }

    /// Whether the entry depends on the object type.
    fn by_type(self) -> bool {
        !matches!(self, Self::Any)
    }
}

/// The object types whose Present_Value is a plain value: the input,
/// output and value types. Any other type's (an Accumulator's, a Lighting
/// Output's, a vendor type's) is T2 at any priority.
const PLAIN_VALUES: &[ObjectType] = &[
    O::ANALOG_INPUT,
    O::ANALOG_OUTPUT,
    O::ANALOG_VALUE,
    O::BINARY_INPUT,
    O::BINARY_OUTPUT,
    O::BINARY_VALUE,
    O::MULTI_STATE_INPUT,
    O::MULTI_STATE_OUTPUT,
    O::MULTI_STATE_VALUE,
    O::BITSTRING_VALUE,
    O::CHARACTERSTRING_VALUE,
    O::DATEPATTERN_VALUE,
    O::DATE_VALUE,
    O::DATETIMEPATTERN_VALUE,
    O::DATETIME_VALUE,
    O::INTEGER_VALUE,
    O::LARGE_ANALOG_VALUE,
    O::OCTETSTRING_VALUE,
    O::POSITIVE_INTEGER_VALUE,
    O::TIMEPATTERN_VALUE,
    O::TIME_VALUE,
];

/// The output types, whose state texts name the state being commanded.
const OUTPUTS: &[ObjectType] = &[O::BINARY_OUTPUT, O::MULTI_STATE_OUTPUT];

/// The allow-list: T1 with no priority, and at a priority whose own tier
/// is T1 (9 to 16).
const PLAIN: &[(On, PropertyIdentifier)] = &[
    (Only(PLAIN_VALUES), P::PRESENT_VALUE),
    (Except(&[O::DEVICE]), P::OBJECT_NAME),
    (Any, P::DESCRIPTION),
    (Any, P::LOCATION),
    (Except(OUTPUTS), P::ACTIVE_TEXT),
    (Except(OUTPUTS), P::INACTIVE_TEXT),
    (Except(OUTPUTS), P::STATE_TEXT),
    (Any, P::UNITS),
];

/// Why an unlisted write is T2.
const UNLISTED: &str =
    "the T1 allow-list holds only plain values, most names and other text, and units";
const OUT_OF_SERVICE: &str = "Out_Of_Service cuts the point off from its physical input or output";
const RELINQUISH_DEFAULT: &str =
    "Relinquish_Default is the value the point falls back to with every slot empty";
const DEVICE_NAME: &str = "peers and tools find a device by its name";
const OUTPUT_TEXT: &str = "on an output it relabels the state being commanded";
const COV_INCREMENT: &str = "a large increment silences change reporting";

/// Unlisted properties with a reason of their own.
const RAISED: &[(PropertyIdentifier, &str)] = &[
    (P::OUT_OF_SERVICE, OUT_OF_SERVICE),
    (P::RELINQUISH_DEFAULT, RELINQUISH_DEFAULT),
    (P::OBJECT_NAME, DEVICE_NAME),
    (P::ACTIVE_TEXT, OUTPUT_TEXT),
    (P::INACTIVE_TEXT, OUTPUT_TEXT),
    (P::STATE_TEXT, OUTPUT_TEXT),
    (P::COV_INCREMENT, COV_INCREMENT),
    (P::CLIENT_COV_INCREMENT, COV_INCREMENT),
];

const COMMAND_PV: &str = "a Command object's Present_Value runs one of its action lists, whose \
                          writes carry their own priorities and may go to other devices";
const PROGRAM_CHANGE: &str =
    "Program_Change loads, runs, halts, restarts or unloads the device's application program";
const PORT_COMMAND: &str = "a Network Port command can restart or disconnect the port, discard \
                            its pending changes or renew its registrations";
const ACTIONS: &str = "a Command object's action lists are the writes its Present_Value runs";
const LOOP_ACTION: &str = "a Loop's Action sets which way it drives its output";
const WRITE_PRIORITY: &str = "it sets the priority this object commands other objects at";
const REFERENCES: &str = "it sets which properties, in this device or others, this object writes";
const LOOP_REFERENCES: &str = "it sets what a control loop reads or drives";
const SCHEDULE: &str = "a Schedule writes its value to the properties it references";
const CALENDAR: &str = "the schedules that follow this Calendar change with its dates";
const TIMER: &str = "a Timer writes to the properties it references as its state changes";
const CHANNEL: &str = "a Channel passes its value on to every property it references";
const CHANNEL_GROUPS: &str = "it decides which group writes a Channel passes on to its members";
const STAGING: &str = "a Staging object drives the properties it references through its stages";
const LIGHTING: &str = "a lighting command carries its own priority, which may be 1";
const SHED: &str = "a load-shed request makes the device cut its equipment's demand";
const PROGRAM_LOCATION: &str = "it says which program the device loads";
const FILE_SIZE: &str = "setting a File's size truncates or extends its contents";
const SLOT: &str = "a Priority_Array element commands or relinquishes a slot directly";
const EVENTS: &str = "it changes whether or when alarms and events are detected and reported";
const RECIPIENTS: &str = "it changes who receives the device's notifications";
const COMMUNICATION: &str = "it changes how the device communicates";
const DEVICE_ID: &str = "it renumbers the device, which every peer finds it by";
const TIME: &str = "it changes the device's clock or how it keeps time";
const AUDIT: &str = "it changes what the device's audit trail records";
const SECURITY: &str = "it changes the network security the device requires";
const AUTHORIZATION: &str =
    "it changes which clients the device authorizes, for what, or whose access tokens it trusts";

/// The named group: T3 at any priority, the first entry that matches
/// deciding.
const COMMANDING: &[(On, PropertyIdentifier, Reach)] = &[
    // The strongest: never sent by an agent.
    (
        Only(&[O::COMMAND]),
        P::PRESENT_VALUE,
        PersonOnly(COMMAND_PV),
    ),
    (
        Only(&[O::PROGRAM]),
        P::PROGRAM_CHANGE,
        PersonOnly(PROGRAM_CHANGE),
    ),
    (
        Only(&[O::NETWORK_PORT]),
        P::COMMAND,
        PersonOnly(PORT_COMMAND),
    ),
    // A slot of the priority array, commanded or relinquished directly.
    (Any, P::PRIORITY_ARRAY, Commanding(SLOT)),
    // What an object writes to other objects, and at what priority.
    (Only(&[O::COMMAND]), P::ACTION, Commanding(ACTIONS)),
    (Only(&[O::LOOP]), P::ACTION, Commanding(LOOP_ACTION)),
    (Any, P::PRIORITY_FOR_WRITING, Commanding(WRITE_PRIORITY)),
    (
        Any,
        P::LIST_OF_OBJECT_PROPERTY_REFERENCES,
        Commanding(REFERENCES),
    ),
    (
        Any,
        P::MANIPULATED_VARIABLE_REFERENCE,
        Commanding(LOOP_REFERENCES),
    ),
    (
        Any,
        P::CONTROLLED_VARIABLE_REFERENCE,
        Commanding(LOOP_REFERENCES),
    ),
    (Any, P::SETPOINT_REFERENCE, Commanding(LOOP_REFERENCES)),
    (Only(&[O::SCHEDULE]), P::PRESENT_VALUE, Commanding(SCHEDULE)),
    (Any, P::WEEKLY_SCHEDULE, Commanding(SCHEDULE)),
    (Any, P::EXCEPTION_SCHEDULE, Commanding(SCHEDULE)),
    (Any, P::SCHEDULE_DEFAULT, Commanding(SCHEDULE)),
    (Any, P::EFFECTIVE_PERIOD, Commanding(SCHEDULE)),
    (Any, P::DATE_LIST, Commanding(CALENDAR)),
    (Only(&[O::TIMER]), P::PRESENT_VALUE, Commanding(TIMER)),
    (Any, P::TIMER_RUNNING, Commanding(TIMER)),
    (Any, P::TIMER_STATE, Commanding(TIMER)),
    (Any, P::STATE_CHANGE_VALUES, Commanding(TIMER)),
    (Only(&[O::CHANNEL]), P::PRESENT_VALUE, Commanding(CHANNEL)),
    (Any, P::CHANNEL_NUMBER, Commanding(CHANNEL_GROUPS)),
    (Any, P::CONTROL_GROUPS, Commanding(CHANNEL_GROUPS)),
    (Only(&[O::STAGING]), P::PRESENT_VALUE, Commanding(STAGING)),
    (Any, P::TARGET_REFERENCES, Commanding(STAGING)),
    (Any, P::STAGES, Commanding(STAGING)),
    (Any, P::LIGHTING_COMMAND, Commanding(LIGHTING)),
    (
        Any,
        P::LIGHTING_COMMAND_DEFAULT_PRIORITY,
        Commanding(LIGHTING),
    ),
    (
        Only(&[O::LOAD_CONTROL]),
        P::REQUESTED_SHED_LEVEL,
        Commanding(SHED),
    ),
    (Only(&[O::LOAD_CONTROL]), P::START_TIME, Commanding(SHED)),
    (Only(&[O::LOAD_CONTROL]), P::SHED_DURATION, Commanding(SHED)),
    (
        Only(&[O::PROGRAM]),
        P::PROGRAM_LOCATION,
        Commanding(PROGRAM_LOCATION),
    ),
    (Only(&[O::FILE]), P::FILE_SIZE, Commanding(FILE_SIZE)),
    // Whether and when alarms and events are raised, and their limits.
    (Any, P::EVENT_ENABLE, Commanding(EVENTS)),
    (Any, P::EVENT_DETECTION_ENABLE, Commanding(EVENTS)),
    (Any, P::EVENT_ALGORITHM_INHIBIT, Commanding(EVENTS)),
    (Any, P::EVENT_ALGORITHM_INHIBIT_REF, Commanding(EVENTS)),
    (Any, P::LIMIT_ENABLE, Commanding(EVENTS)),
    (Any, P::HIGH_LIMIT, Commanding(EVENTS)),
    (Any, P::LOW_LIMIT, Commanding(EVENTS)),
    (Any, P::DEADBAND, Commanding(EVENTS)),
    (Any, P::TIME_DELAY, Commanding(EVENTS)),
    (Any, P::TIME_DELAY_NORMAL, Commanding(EVENTS)),
    (Any, P::NOTIFICATION_CLASS, Commanding(EVENTS)),
    (Any, P::NOTIFY_TYPE, Commanding(EVENTS)),
    (Any, P::ALARM_VALUE, Commanding(EVENTS)),
    (Any, P::ALARM_VALUES, Commanding(EVENTS)),
    (Any, P::FAULT_VALUES, Commanding(EVENTS)),
    (Any, P::FAULT_HIGH_LIMIT, Commanding(EVENTS)),
    (Any, P::FAULT_LOW_LIMIT, Commanding(EVENTS)),
    (Any, P::FAULT_PARAMETERS, Commanding(EVENTS)),
    (Any, P::EVENT_PARAMETERS, Commanding(EVENTS)),
    (Any, P::RELIABILITY_EVALUATION_INHIBIT, Commanding(EVENTS)),
    (Any, P::LIFE_SAFETY_ALARM_VALUES, Commanding(EVENTS)),
    (Any, P::ACCESS_ALARM_EVENTS, Commanding(EVENTS)),
    (Any, P::ERROR_LIMIT, Commanding(EVENTS)),
    (Any, P::LOW_DIFF_LIMIT, Commanding(EVENTS)),
    (Any, P::MASKED_ALARM_VALUES, Commanding(EVENTS)),
    (Any, P::ACK_REQUIRED, Commanding(EVENTS)),
    (Any, P::PRIORITY, Commanding(EVENTS)),
    (
        Only(&[O::EVENT_ENROLLMENT]),
        P::OBJECT_PROPERTY_REFERENCE,
        Commanding(EVENTS),
    ),
    // Who hears from the device.
    (Any, P::RECIPIENT_LIST, Commanding(RECIPIENTS)),
    (Any, P::SUBSCRIBED_RECIPIENTS, Commanding(RECIPIENTS)),
    (Any, P::PROCESS_IDENTIFIER_FILTER, Commanding(RECIPIENTS)),
    (Any, P::PORT_FILTER, Commanding(RECIPIENTS)),
    (Any, P::LOCAL_FORWARDING_ONLY, Commanding(RECIPIENTS)),
    (
        Any,
        P::RESTART_NOTIFICATION_RECIPIENTS,
        Commanding(RECIPIENTS),
    ),
    (Any, P::COVU_RECIPIENTS, Commanding(RECIPIENTS)),
    (Any, P::AUDIT_NOTIFICATION_RECIPIENT, Commanding(RECIPIENTS)),
    // How the device communicates.
    (
        Only(&[O::DEVICE]),
        P::OBJECT_IDENTIFIER,
        Commanding(DEVICE_ID),
    ),
    (Any, P::APDU_TIMEOUT, Commanding(COMMUNICATION)),
    (Any, P::APDU_SEGMENT_TIMEOUT, Commanding(COMMUNICATION)),
    (Any, P::NUMBER_OF_APDU_RETRIES, Commanding(COMMUNICATION)),
    (Any, P::MAX_APDU_LENGTH_ACCEPTED, Commanding(COMMUNICATION)),
    (Any, P::MAX_SEGMENTS_ACCEPTED, Commanding(COMMUNICATION)),
    (Any, P::SEGMENTATION_SUPPORTED, Commanding(COMMUNICATION)),
    (Any, P::MAX_MANAGER, Commanding(COMMUNICATION)),
    (Any, P::MAX_INFO_FRAMES, Commanding(COMMUNICATION)),
    (Any, P::DEVICE_ADDRESS_BINDING, Commanding(COMMUNICATION)),
    (Any, P::SUBORDINATE_PROXY_ENABLE, Commanding(COMMUNICATION)),
    (
        Any,
        P::AUTO_SUBORDINATE_DISCOVERY,
        Commanding(COMMUNICATION),
    ),
    (
        Any,
        P::MANUAL_SUBORDINATE_ADDRESS_BINDING,
        Commanding(COMMUNICATION),
    ),
    (
        Any,
        P::SUBORDINATE_ADDRESS_BINDING,
        Commanding(COMMUNICATION),
    ),
    (Any, P::COVU_PERIOD, Commanding(COMMUNICATION)),
    // The Device's device address proxy (revision 27). Its enable and
    // timeout are Network Port settings, T3 with that object type.
    (
        Any,
        P::DEVICE_ADDRESS_PROXY_TABLE,
        Commanding(COMMUNICATION),
    ),
    (
        Any,
        P::MAX_PROXIED_I_AMS_PER_SECOND,
        Commanding(COMMUNICATION),
    ),
    (Any, P::BASE_DEVICE_SECURITY_POLICY, Commanding(SECURITY)),
    (
        Any,
        P::NETWORK_ACCESS_SECURITY_POLICIES,
        Commanding(SECURITY),
    ),
    // The Device's authorization (revision 29).
    (Any, P::AUTHORIZATION_SERVER, Commanding(AUTHORIZATION)),
    (Any, P::AUTHORIZATION_POLICY, Commanding(AUTHORIZATION)),
    (Any, P::AUTHORIZATION_GROUPS, Commanding(AUTHORIZATION)),
    (Any, P::AUTHORIZATION_SCOPE, Commanding(AUTHORIZATION)),
    (Any, P::AUTHORIZATION_CACHE, Commanding(AUTHORIZATION)),
    (Any, P::AUTHORIZATION_STATUS, Commanding(AUTHORIZATION)),
    // How the device keeps time.
    (Any, P::LOCAL_DATE, Commanding(TIME)),
    (Any, P::LOCAL_TIME, Commanding(TIME)),
    (Any, P::UTC_OFFSET, Commanding(TIME)),
    (Any, P::DAYLIGHT_SAVINGS_STATUS, Commanding(TIME)),
    (Any, P::TIME_SYNCHRONIZATION_RECIPIENTS, Commanding(TIME)),
    (
        Any,
        P::UTC_TIME_SYNCHRONIZATION_RECIPIENTS,
        Commanding(TIME),
    ),
    (Any, P::TIME_SYNCHRONIZATION_INTERVAL, Commanding(TIME)),
    (Only(&[O::DEVICE]), P::ALIGN_INTERVALS, Commanding(TIME)),
    (Only(&[O::DEVICE]), P::INTERVAL_OFFSET, Commanding(TIME)),
    // What the audit trail records.
    (Any, P::AUDIT_LEVEL, Commanding(AUDIT)),
    (Any, P::AUDITABLE_OPERATIONS, Commanding(AUDIT)),
    (Any, P::AUDIT_PRIORITY_FILTER, Commanding(AUDIT)),
    (Any, P::MONITORED_OBJECTS, Commanding(AUDIT)),
    (Only(&[O::AUDIT_LOG]), P::ENABLE, Commanding(AUDIT)),
    (Only(&[O::AUDIT_LOG]), P::RECORD_COUNT, Commanding(AUDIT)),
    (Only(&[O::AUDIT_LOG]), P::BUFFER_SIZE, Commanding(AUDIT)),
];

/// Why a plan grant never covers a property in `REDIRECTING`.
const REDIRECT: &str = "a plan grant never covers a property whose value is itself a priority, \
                        an address or a place the device writes or reports to, or what an \
                        object writes to others at its own priority, which its device and \
                        priority ranges don't bound";

/// The properties whose value is itself a priority, an address or a place
/// the device writes or reports to, or what an object writes to its
/// references at its own priority. Every one is in the named group too;
/// an MCP plan grant never covers them, whatever it names (#2973).
const REDIRECTING: &[(On, PropertyIdentifier)] = &[
    // A priority, or a value that carries one, or a slot written directly.
    (Any, P::PRIORITY_FOR_WRITING),
    (Any, P::LIGHTING_COMMAND_DEFAULT_PRIORITY),
    (Any, P::LIGHTING_COMMAND),
    (Any, P::PRIORITY_ARRAY),
    // Where an object writes: action lists, members, loop and stage
    // references.
    (Only(&[O::COMMAND]), P::ACTION),
    (Any, P::LIST_OF_OBJECT_PROPERTY_REFERENCES),
    (Any, P::MANIPULATED_VARIABLE_REFERENCE),
    (Any, P::CONTROLLED_VARIABLE_REFERENCE),
    (Any, P::SETPOINT_REFERENCE),
    (Any, P::TARGET_REFERENCES),
    // What an object writes to its references, at its own priority: the
    // same objects' Present_Value is never covered either.
    (Any, P::WEEKLY_SCHEDULE),
    (Any, P::EXCEPTION_SCHEDULE),
    (Any, P::SCHEDULE_DEFAULT),
    (Any, P::EFFECTIVE_PERIOD),
    (Any, P::DATE_LIST),
    (Any, P::TIMER_STATE),
    (Any, P::TIMER_RUNNING),
    (Any, P::STAGES),
    // Whom the device reports to, and the addresses it sends to.
    (Any, P::RECIPIENT_LIST),
    (Any, P::SUBSCRIBED_RECIPIENTS),
    (Any, P::RESTART_NOTIFICATION_RECIPIENTS),
    (Any, P::COVU_RECIPIENTS),
    (Any, P::AUDIT_NOTIFICATION_RECIPIENT),
    (Any, P::TIME_SYNCHRONIZATION_RECIPIENTS),
    (Any, P::UTC_TIME_SYNCHRONIZATION_RECIPIENTS),
    (Any, P::DEVICE_ADDRESS_BINDING),
    (Any, P::MANUAL_SUBORDINATE_ADDRESS_BINDING),
    (Any, P::SUBORDINATE_ADDRESS_BINDING),
    (Any, P::DEVICE_ADDRESS_PROXY_TABLE),
    // The device whose access tokens it trusts, and their keys.
    (Any, P::AUTHORIZATION_SERVER),
];

const ACCESS: &str =
    "access control: it can change who may go where, or how doors and credentials behave";
const LIFE_SAFETY: &str = "life safety: it can change how the device detects or announces danger";
const LIFTS: &str = "lifts and escalators carry people";
const PORT: &str =
    "a Network Port setting changes how the device talks on that network once it takes effect";

/// Object types whose every setting has a safety effect: T3 at any
/// priority, bar the allow-list (name, description, location, texts, units).
const SAFETY_TYPES: &[(ObjectType, &str)] = &[
    (O::ACCESS_DOOR, ACCESS),
    (O::ACCESS_POINT, ACCESS),
    (O::ACCESS_ZONE, ACCESS),
    (O::ACCESS_USER, ACCESS),
    (O::ACCESS_RIGHTS, ACCESS),
    (O::ACCESS_CREDENTIAL, ACCESS),
    (O::CREDENTIAL_DATA_INPUT, ACCESS),
    (O::LIFE_SAFETY_POINT, LIFE_SAFETY),
    (O::LIFE_SAFETY_ZONE, LIFE_SAFETY),
    (O::ELEVATOR_GROUP, LIFTS),
    (O::LIFT, LIFTS),
    (O::ESCALATOR, LIFTS),
    (O::NETWORK_PORT, PORT),
];

#[cfg(test)]
#[path = "tiers_tests.rs"]
mod tests;
