//! What the server may change (#2068; design §7.2, §7.3): whether the
//! write tools are offered at all, who may approve a write, and the
//! workspace whose ledger and audit log every change goes through.
//!
//! The default offers no write tool. A profile opts in with
//! `mcp_writes = "elicit"`: the client's own confirmation (an elicitation
//! form) may then approve T1 writes, never T2 or T3, because the server
//! can't check that a person answered it. `mcp_arm = "elicit"` lets that
//! form arm a time-boxed write session too. A [`PlanGrant`], approved by a
//! person in a terminal, approves the writes it names without a prompt.
//! Over MCP a write off the allow-list is T3 at any priority (#2973), and
//! the strongest group (a Command object's Present_Value, Program_Change,
//! a Network Port's Command) is never sent, whatever approves it. A plan
//! grant names properties, not object types, so it never covers a write
//! whose tier comes from the object type, nor one whose value is itself a
//! priority or a place to write or report to: a person approves those.

use std::path::{Path, PathBuf};

use bacnet_tool::safety::{Tier, tiers};
use bacnet_types::enums::{ObjectType, PropertyIdentifier};

/// Whether the write tools are offered (`mcp_writes`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum WriteMode {
    /// No write tool is listed: the default.
    #[default]
    Never,
    /// `bacnet_write` and `bacnet_revert` are listed; a client's
    /// confirmation may approve T1 writes.
    Elicit,
}

/// How a write session may be armed (`mcp_arm`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ArmMode {
    /// Not by the client: only a plan grant's window counts as armed.
    #[default]
    Never,
    /// The confirmation form of a write while unarmed arms a session too.
    Elicit,
}

/// Where changes are recorded: the profile's workspace, which holds the
/// ledger and the audit log the TUI shares.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Workspace {
    /// The workspace directory.
    pub dir: PathBuf,
    /// The profile's name, for audit records.
    pub profile: Option<String>,
    /// `BIP`, `BIP6`, `SC` or `MSTP`, for audit records.
    pub transport: &'static str,
    /// The local address, for audit records.
    pub local: String,
}

/// A commissioning plan a person approved in a terminal (`bacnet mcp
/// authorize`): the writes it names run without a prompt, up to its
/// budget and until it expires (8 hours at most).
///
/// Its budget is counted in the profile workspace, beside the ledger, for
/// this authorization ([`start_budget`](Self::start_budget)), so a restart
/// doesn't reset it. A count that is missing, can't be read, belongs to
/// another authorization or can't be saved refuses the plan's writes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanGrant {
    /// The device instances it covers, as inclusive ranges.
    pub devices: Vec<(u32, u32)>,
    /// The properties it may write.
    pub properties: Vec<PropertyIdentifier>,
    /// The lowest and highest priority it may command, inclusive; 6 is
    /// refused whatever the range (Clause 19.2.3).
    pub priorities: (u8, u8),
    /// How many writes it allows, across restarts, for this
    /// authorization.
    pub max_writes: u32,
    /// When `bacnet mcp authorize` approved it, in seconds since the Unix
    /// epoch: with its terms, this names the authorization its count is
    /// kept for, so authorizing again starts a fresh count.
    pub authorized_unix: u64,
    /// When it ends, in seconds since the Unix epoch.
    pub expires_unix: u64,
    /// Why it was granted, for the audit log.
    pub reason: Option<String>,
}

/// The longest a plan grant may last, in seconds.
pub const MAX_PLAN_SECS: u64 = 8 * 3_600;

/// The most writes a plan grant may allow.
pub const MAX_PLAN_WRITES: u32 = 10_000;

/// The most writes one `bacnet_write` call may make.
pub const MAX_WRITES: usize = 20;

/// Why a plan grant leaves a write whose tier the object type decides to a
/// person.
pub(crate) const TYPE_BOUND: &str = "a plan grant names properties, not object types, so it never \
                              covers a write whose tier comes from the object type";

/// Why a plan grant leaves the strongest group to a person.
pub(crate) const PERSON_ONLY: &str = "a plan grant never covers a write that is for a person only";

/// Why a plan grant never covers a write to `property` of an object of
/// `object_type`, whatever it names (#2973): it is for a person only
/// ([`tiers::Reach::person_only`], checked first and on its own, though
/// every such entry is type-bound too), its value is itself a priority, an
/// address or a place to write or report to, or what an object writes at
/// its own priority ([`tiers::redirects`]), or its tier above T1 comes
/// from the object type ([`tiers::by_type`]), which a plan can't name. The
/// table is a floor at any priority, so the priority doesn't change this.
fn left_to_a_person(object_type: ObjectType, property: PropertyIdentifier) -> Option<&'static str> {
    let reach = tiers::reach(object_type, property);
    if reach.person_only().is_some() {
        return Some(PERSON_ONLY);
    }
    tiers::redirects(object_type, property).or_else(|| {
        let raised = reach.tier() > Tier::T1;
        (raised && tiers::by_type(object_type, property)).then_some(TYPE_BOUND)
    })
}

impl PlanGrant {
    /// Start this authorization's write count at zero in `workspace` (the
    /// profile's): `bacnet mcp authorize` calls it before it records the
    /// authorization. Until it has, the plan's writes are refused.
    pub fn start_budget(&self, workspace: &Path) -> Result<(), String> {
        crate::writes::budget::write(workspace, self, 0)
    }

    /// The writes counted for this authorization in `workspace`, or why
    /// there is no count to trust (and the plan's writes are refused).
    pub fn budget_used(&self, workspace: &Path) -> Result<u32, String> {
        crate::writes::budget::read(workspace, self)
    }

    /// Whether it covers device `device`.
    pub fn covers_device(&self, device: u32) -> bool {
        self.devices
            .iter()
            .any(|&(low, high)| (low..=high).contains(&device))
    }

    /// Whether it covers a write to `target` (an object type and property)
    /// on `device` at `priority` (none for a property that isn't
    /// commandable). It names the property; a write with a priority needs
    /// that priority in its range, never 6. Whatever it names, it never
    /// covers a write [`leaves_to_a_person`](Self::leaves_to_a_person)
    /// gives a reason for (#2973), at any priority: the strongest group,
    /// for a person only; one whose tier comes from its object type (a
    /// Schedule's, Accumulator's or Access Door's Present_Value, an Audit
    /// Log's Enable, a setting raised only because its object is access
    /// control, life safety, a lift or a Network Port); or one whose value
    /// is a priority, an address or a place to write or report to, or what
    /// an object writes at its own priority (a Schedule's weekly schedule).
    /// A property in the named group on every object type (an alarm limit,
    /// an enable or a delay) is covered where the plan names it, on those
    /// objects too.
    pub fn covers(
        &self,
        device: u32,
        (object_type, property): (ObjectType, PropertyIdentifier),
        priority: Option<u8>,
    ) -> bool {
        let (low, high) = self.priorities;
        let in_range = priority.is_none_or(|p| p != 6 && (low..=high).contains(&p));
        self.covers_device(device)
            && self.properties.contains(&property)
            && in_range
            && left_to_a_person(object_type, property).is_none()
    }

    /// Why a write the plan lists, on a device it covers, is still left to
    /// a person: it is for a person only (`PERSON_ONLY`), its tier comes
    /// from the object type (`TYPE_BOUND`), or its value is a priority, an
    /// address or a place to write or report to, or what an object writes
    /// at its own priority. `None` when the plan doesn't list it, or
    /// doesn't leave it.
    pub fn leaves_to_a_person(
        &self,
        device: u32,
        (object_type, property): (ObjectType, PropertyIdentifier),
    ) -> Option<&'static str> {
        if !(self.covers_device(device) && self.properties.contains(&property)) {
            return None;
        }
        left_to_a_person(object_type, property)
    }

    fn validate(&self) -> Result<(), String> {
        if self.devices.is_empty() || self.properties.is_empty() {
            return Err("plan: name its devices and properties".into());
        }
        for &(low, high) in &self.devices {
            if low > high || high > bacnet_types::primitives::ObjectIdentifier::MAX_INSTANCE {
                return Err(format!("plan: devices {low}-{high} is not a range"));
            }
        }
        let (low, high) = self.priorities;
        if low == 0 || low > high || high > 16 {
            return Err(format!("plan: priorities {low}-{high} is not within 1-16"));
        }
        if !(1..=MAX_PLAN_WRITES).contains(&self.max_writes) {
            return Err(format!("plan: max_writes must be 1 to {MAX_PLAN_WRITES}"));
        }
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| since.as_secs());
        if self.expires_unix > now.saturating_add(MAX_PLAN_SECS) {
            return Err(format!(
                "plan: it may run at most {} hours from now",
                MAX_PLAN_SECS / 3_600
            ));
        }
        Ok(())
    }
}

/// What the server may change.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WritePolicy {
    /// Whether the write tools are offered.
    pub mode: WriteMode,
    /// How a write session may be armed.
    pub arm: ArmMode,
    /// A plan grant, if one was approved.
    pub plan: Option<PlanGrant>,
    /// The profile's workspace; writes need one.
    pub workspace: Option<Workspace>,
}

impl WritePolicy {
    /// Whether the write tools are offered.
    pub fn offered(&self) -> bool {
        self.mode == WriteMode::Elicit
    }

    /// Check it before anything starts.
    pub(crate) fn validate(&self) -> Result<(), String> {
        if self.plan.is_some() && !self.offered() {
            return Err("a plan grant needs mcp_writes = \"elicit\"".into());
        }
        if self.offered() && self.workspace.is_none() {
            return Err("writes need a profile workspace for the ledger and the audit log".into());
        }
        if self.arm == ArmMode::Elicit && !self.offered() {
            return Err("mcp_arm = \"elicit\" needs mcp_writes = \"elicit\"".into());
        }
        self.plan.as_ref().map_or(Ok(()), PlanGrant::validate)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn now() -> u64 {
        crate::writes::unix_now()
    }

    fn grant() -> PlanGrant {
        PlanGrant {
            devices: vec![(10, 20)],
            properties: vec![PropertyIdentifier::PRESENT_VALUE],
            priorities: (1, 16),
            max_writes: 5,
            authorized_unix: now(),
            expires_unix: now() + 60,
            reason: None,
        }
    }

    /// Priority 6 is outside every plan, even one whose range spans it;
    /// the device, property and range are each checked.
    #[test]
    fn a_plan_covers_its_devices_properties_and_priorities_but_never_6() {
        let plan = grant();
        let pv = (ObjectType::ANALOG_OUTPUT, PropertyIdentifier::PRESENT_VALUE);
        assert!(plan.covers(10, pv, Some(1)) && plan.covers(20, pv, Some(16)));
        let av = (ObjectType::ANALOG_VALUE, PropertyIdentifier::PRESENT_VALUE);
        assert!(plan.covers(15, av, None), "not commandable");
        assert!(!plan.covers(15, pv, Some(6)));
        assert!(!plan.covers(21, pv, Some(8)));
        let oos = (
            ObjectType::ANALOG_OUTPUT,
            PropertyIdentifier::OUT_OF_SERVICE,
        );
        assert!(!plan.covers(15, oos, None));
        let narrow = PlanGrant {
            priorities: (8, 16),
            ..grant()
        };
        assert!(!narrow.covers(15, pv, Some(7)));
    }

    /// A write the table raises above T1 is covered only when the plan
    /// names it (#2973): Present_Value names a plain value on the input,
    /// output and value types only, so a Schedule's is never covered; a
    /// raised property the plan lists is; the strongest group never is.
    #[test]
    fn a_plan_covers_a_raised_write_only_when_it_names_it() {
        let plan = PlanGrant {
            properties: vec![
                PropertyIdentifier::PRESENT_VALUE,
                PropertyIdentifier::OUT_OF_SERVICE,
                PropertyIdentifier::PROGRAM_CHANGE,
            ],
            ..grant()
        };
        let schedule = (ObjectType::SCHEDULE, PropertyIdentifier::PRESENT_VALUE);
        assert!(
            !plan.covers(15, schedule, None),
            "not named by present-value"
        );
        let oos = (ObjectType::ANALOG_INPUT, PropertyIdentifier::OUT_OF_SERVICE);
        assert!(plan.covers(15, oos, None), "named");
        let limit = (ObjectType::ANALOG_VALUE, PropertyIdentifier::HIGH_LIMIT);
        assert!(!plan.covers(15, limit, None), "not named");
        let command = (ObjectType::COMMAND, PropertyIdentifier::PRESENT_VALUE);
        assert!(!plan.covers(15, command, None) && !plan.covers(15, command, Some(16)));
        let program = (ObjectType::PROGRAM, PropertyIdentifier::PROGRAM_CHANGE);
        assert!(!plan.covers(15, program, None), "listed, and still never");
    }

    /// The strongest group is never covered, at any priority in the plan's
    /// range or with none, and the reason is its own: the check is
    /// explicit, not left to the type-bound rule that also holds (#2973).
    #[test]
    fn a_plan_never_covers_the_strongest_group() {
        use ObjectType as O;
        use PropertyIdentifier as P;
        let plan = PlanGrant {
            properties: vec![P::PRESENT_VALUE, P::PROGRAM_CHANGE, P::COMMAND],
            ..grant()
        };
        for target in [
            (O::COMMAND, P::PRESENT_VALUE),
            (O::PROGRAM, P::PROGRAM_CHANGE),
            (O::NETWORK_PORT, P::COMMAND),
        ] {
            assert!(tiers::reach(target.0, target.1).person_only().is_some());
            for priority in [None, Some(1), Some(9), Some(16)] {
                assert!(
                    !plan.covers(15, target, priority),
                    "{target:?} {priority:?}"
                );
            }
            assert_eq!(plan.leaves_to_a_person(15, target), Some(PERSON_ONLY));
        }
    }

    /// A property whose value is itself a priority or a place to write or
    /// report to is never covered, even where the plan names it and its
    /// priorities are 9 to 16 (#2973): Priority_For_Writing could be set to
    /// 1 or 6, a reference, recipient list or address binding could point
    /// outside the plan's devices, and a weekly schedule makes its object
    /// write at its own priority. Alarm limits, enables and delays stay
    /// covered where the plan names them.
    #[test]
    fn a_plan_never_covers_a_priority_or_a_write_target() {
        use ObjectType as O;
        use PropertyIdentifier as P;
        let left = [
            (O::SCHEDULE, P::PRIORITY_FOR_WRITING),
            (O::LIGHTING_OUTPUT, P::LIGHTING_COMMAND_DEFAULT_PRIORITY),
            (O::LIGHTING_OUTPUT, P::LIGHTING_COMMAND),
            (O::COMMAND, P::ACTION),
            (O::SCHEDULE, P::LIST_OF_OBJECT_PROPERTY_REFERENCES),
            (O::CHANNEL, P::LIST_OF_OBJECT_PROPERTY_REFERENCES),
            (O::LOOP, P::MANIPULATED_VARIABLE_REFERENCE),
            (O::STAGING, P::TARGET_REFERENCES),
            (O::NOTIFICATION_CLASS, P::RECIPIENT_LIST),
            (O::DEVICE, P::TIME_SYNCHRONIZATION_RECIPIENTS),
            (O::ANALOG_OUTPUT, P::PRIORITY_ARRAY),
            (O::SCHEDULE, P::WEEKLY_SCHEDULE),
            (O::SCHEDULE, P::EFFECTIVE_PERIOD),
            (O::CALENDAR, P::DATE_LIST),
            (O::TIMER, P::TIMER_STATE),
            (O::STAGING, P::STAGES),
            (O::DEVICE, P::DEVICE_ADDRESS_BINDING),
            (O::DEVICE, P::SUBORDINATE_ADDRESS_BINDING),
            (O::DEVICE, P::DEVICE_ADDRESS_PROXY_TABLE),
            (O::DEVICE, P::AUTHORIZATION_SERVER),
        ];
        let kept = [
            (O::ANALOG_VALUE, P::HIGH_LIMIT),
            (O::ANALOG_VALUE, P::EVENT_ENABLE),
            (O::ANALOG_VALUE, P::TIME_DELAY),
            (O::BINARY_INPUT, P::ALARM_VALUE),
        ];
        let plan = PlanGrant {
            properties: left.iter().chain(&kept).map(|(_, p)| *p).collect(),
            priorities: (9, 16),
            ..grant()
        };
        for target in left {
            for priority in [None, Some(9), Some(16)] {
                assert!(
                    !plan.covers(15, target, priority),
                    "{target:?} {priority:?}"
                );
            }
            let why = plan.leaves_to_a_person(15, target).unwrap();
            assert!(why.contains("itself a priority"), "{target:?}: {why}");
        }
        for target in kept {
            assert!(plan.covers(15, target, None), "{target:?}");
            assert_eq!(plan.leaves_to_a_person(15, target), None, "{target:?}");
        }
        // Not listed: nothing to leave.
        let unlisted = (O::DEVICE, P::RESTART_NOTIFICATION_RECIPIENTS);
        assert_eq!(plan.leaves_to_a_person(15, unlisted), None);
    }

    /// A write whose tier comes from its object type is left to a person
    /// (#2973): a plan names properties, so at any priority it covers
    /// neither an Access Door's nor a Schedule's Present_Value, nor
    /// Out_Of_Service on a safety object, nor an Audit Log's Enable. A
    /// property in the named group on every object type is covered where
    /// the plan names it, and a plain value at a priority keeps the
    /// priority's tier.
    #[test]
    fn a_plan_never_covers_a_write_whose_tier_comes_from_its_object_type() {
        use ObjectType as O;
        use PropertyIdentifier as P;
        let plan = PlanGrant {
            properties: vec![
                P::PRESENT_VALUE,
                P::OUT_OF_SERVICE,
                P::ENABLE,
                P::HIGH_LIMIT,
                P::EVENT_ENABLE,
            ],
            ..grant()
        };
        for target in [
            (O::ACCESS_DOOR, P::PRESENT_VALUE),
            (O::SCHEDULE, P::PRESENT_VALUE),
        ] {
            for priority in [None, Some(16)] {
                assert!(
                    !plan.covers(15, target, priority),
                    "{target:?} {priority:?}"
                );
            }
            assert_eq!(plan.leaves_to_a_person(15, target), Some(TYPE_BOUND));
        }
        for ty in [
            O::LIFE_SAFETY_POINT,
            O::ACCESS_DOOR,
            O::LIFT,
            O::NETWORK_PORT,
        ] {
            let target = (ty, P::OUT_OF_SERVICE);
            assert!(!plan.covers(15, target, None), "{ty:?}");
            assert_eq!(plan.leaves_to_a_person(15, target), Some(TYPE_BOUND));
        }
        assert!(!plan.covers(15, (O::AUDIT_LOG, P::ENABLE), None));
        for target in [
            (O::ANALOG_VALUE, P::HIGH_LIMIT),
            (O::ACCESS_DOOR, P::EVENT_ENABLE),
            (O::ANALOG_INPUT, P::OUT_OF_SERVICE),
        ] {
            assert!(plan.covers(15, target, None), "{target:?}");
            assert_eq!(plan.leaves_to_a_person(15, target), None);
        }
        assert!(plan.covers(15, (O::ANALOG_OUTPUT, P::PRESENT_VALUE), Some(16)));
    }

    /// A Present_Value the allow-list doesn't take (an Accumulator's, a
    /// vendor object's) is T2 at any priority, the table being a floor, so
    /// a plan's `present-value` covers it neither with no priority nor at
    /// 16 on a device that shows a Priority_Array for it (#2973).
    #[test]
    fn a_raised_present_value_is_not_covered() {
        let plan = grant();
        for ty in [ObjectType::ACCUMULATOR, ObjectType::from_raw(130)] {
            let target = (ty, PropertyIdentifier::PRESENT_VALUE);
            assert_eq!(tiers::reach(ty, target.1).tier(), Tier::T2, "{ty:?}");
            for priority in [None, Some(9), Some(16)] {
                assert!(!plan.covers(15, target, priority), "{ty:?} {priority:?}");
            }
            assert_eq!(plan.leaves_to_a_person(15, target), Some(TYPE_BOUND));
        }
    }

    /// A plan may not run more than 8 hours from now.
    #[test]
    fn a_plan_lasts_at_most_eight_hours() {
        assert!(grant().validate().is_ok());
        let long = PlanGrant {
            expires_unix: now() + MAX_PLAN_SECS + 60,
            ..grant()
        };
        assert!(long.validate().is_err());
    }
}
