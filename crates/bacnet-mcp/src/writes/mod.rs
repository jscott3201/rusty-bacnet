//! Writes over MCP (#2068; design §7): the server's write session, who may
//! approve a write ([`Approver`], and its waiting form [`WaitingApprover`]),
//! the sealed confirmation state ([`seal`]), and the MCP front end as a
//! caller of the shared write desk (`bacnet_tool::safety::desk`), which owns
//! the ledger and the audit log.
//!
//! The tools themselves are `tools/write.rs` and `tools/revert.rs`; an
//! attached session's writes go through the TUI ([`tui`], #2185).

pub(crate) mod budget;
pub(crate) mod notify;
pub(crate) mod seal;
pub(crate) mod tui;

use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use bacnet_tool::safety::certs::CertFiles;
use bacnet_tool::safety::desk::{Caller, Waiting};
use bacnet_tool::safety::{DEFAULT_MINUTES, Level, Preview, Tier, tiers};
use bacnet_types::enums::{ObjectType, PropertyIdentifier};
use bacnet_types::hex;
use bacnet_types::sync::MutexExt;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use tokio::time::Instant;

use self::notify::Signals;
use self::seal::Sealer;
use crate::policy::{ArmMode, PlanGrant, WritePolicy};

/// The server's write state: its armed session, the plan grant's budget
/// spent, the confirmation sealer, the signals that tell subscribers of
/// `bacnet://session` and `bacnet://ledger` they changed, and which Files
/// each device's BACnet/SC ports name, as read this session (#3117).
pub(crate) struct Writes {
    pub(crate) sealer: Sealer,
    /// Which Files each device's BACnet/SC ports name, read before the
    /// first write that reaches a File's contents there; a write or revert
    /// to one is for a person only.
    pub(crate) certs: CertFiles,
    armed: Mutex<Option<Armed>>,
    /// The plan grant's writes as last read from or saved to the
    /// workspace's count ([`budget`]), which is what a write is checked
    /// against; never lowered while the server runs.
    plan_used: AtomicU32,
    /// Why the plan grant's count couldn't be read, when it last
    /// couldn't: the plan's writes are refused meanwhile, and the session
    /// says so.
    count_error: Mutex<Option<String>>,
    pub(crate) signals: Signals,
    /// Set while the server waits for an older client to confirm a write
    /// (#2158): one such request at a time.
    asking: AtomicBool,
    /// Fail the next count saves, for tests.
    #[cfg(test)]
    pub(crate) budget_fault: AtomicBool,
    /// Seconds added to the wall clock, for tests.
    #[cfg(test)]
    pub(crate) wall_offset: std::sync::atomic::AtomicU64,
}

/// The one confirmation an older client is being asked for, held until it
/// is answered or given up.
pub(crate) struct Asking<'a>(&'a AtomicBool);

impl Drop for Asking<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

/// An armed write session: until when, and the reason given.
#[derive(Debug, Clone)]
struct Armed {
    until: Instant,
    reason: Option<String>,
}

impl Writes {
    /// The write state under `policy`, with a plan grant's count as the
    /// workspace keeps it ([`budget::load`]).
    pub(crate) fn new(policy: &WritePolicy) -> Self {
        let (used, count_error) = budget::load(policy);
        Self {
            sealer: Sealer::new(),
            certs: CertFiles::new(),
            armed: Mutex::new(None),
            plan_used: AtomicU32::new(used),
            count_error: Mutex::new(count_error),
            signals: Signals::default(),
            asking: AtomicBool::new(false),
            #[cfg(test)]
            budget_fault: AtomicBool::new(false),
            #[cfg(test)]
            wall_offset: std::sync::atomic::AtomicU64::new(0),
        }
    }

    /// Seconds since the Unix epoch, on the clock a plan grant's window is
    /// checked against.
    pub(crate) fn wall_now(&self) -> u64 {
        #[cfg(test)]
        return unix_now().saturating_add(self.wall_offset.load(Ordering::Relaxed));
        #[cfg(not(test))]
        unix_now()
    }

    /// Claim the one confirmation request an older client may have
    /// waiting, unless another holds it.
    pub(crate) fn ask(&self) -> Option<Asking<'_>> {
        self.asking
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
            .then(|| Asking(&self.asking))
    }

    fn armed(&self) -> Option<Armed> {
        self.armed.locked().clone()
    }

    /// Whether a write session is armed now.
    pub(crate) fn is_armed(&self) -> bool {
        self.armed().is_some_and(|a| Instant::now() < a.until)
    }

    /// Seconds left in the armed session, if one is armed.
    pub(crate) fn armed_for(&self) -> Option<u64> {
        self.armed()
            .and_then(|a| a.until.checked_duration_since(Instant::now()))
            .map(|left| left.as_secs())
    }

    /// When the armed session ends, if one is armed now.
    pub(crate) fn armed_until(&self) -> Option<Instant> {
        self.armed()
            .map(|a| a.until)
            .filter(|until| Instant::now() < *until)
    }

    /// Arm a write session for `minutes`.
    pub(crate) fn arm(&self, minutes: u32, reason: Option<String>) {
        let until = Instant::now() + Duration::from_secs(u64::from(minutes) * 60);
        *self.armed.locked() = Some(Armed { until, reason });
        self.signals.session_changed();
    }

    /// The armed session's reason, for audit records.
    pub(crate) fn reason(&self) -> Option<String> {
        self.armed().and_then(|a| a.reason)
    }

    /// The plan grant, while it is in force: not expired, budget left (as
    /// last counted; [`spend`](Self::spend) reads the count again).
    /// Checked on every write: a clock set back past the plan's start
    /// can't stretch it beyond its 8 hours either.
    pub(crate) fn plan<'a>(&self, policy: &'a WritePolicy) -> Option<&'a PlanGrant> {
        let now = self.wall_now();
        policy.plan.as_ref().filter(|plan| {
            in_window(plan, now) && self.plan_used.load(Ordering::Relaxed) < plan.max_writes
        })
    }

    /// The level a write runs at: armed while a session or a plan grant
    /// is in force (never `dangerous` over MCP), expired once a session
    /// has run out, read-only otherwise.
    pub(crate) fn level(&self, policy: &WritePolicy) -> Level {
        if self.is_armed() || self.plan(policy).is_some() {
            Level::Armed { dangerous: false }
        } else if self.armed().is_some() {
            Level::Expired
        } else {
            Level::ReadOnly
        }
    }
}

/// Whether `plan`'s window is open at `now` (seconds since the Unix
/// epoch): before its end, and no more than 8 hours before it, so a clock
/// set back can't stretch it either.
pub(crate) fn in_window(plan: &PlanGrant, now: u64) -> bool {
    now < plan.expires_unix && plan.expires_unix <= now.saturating_add(crate::policy::MAX_PLAN_SECS)
}

/// Seconds since the Unix epoch.
pub(crate) fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

/// How a write was approved, as the audit log and the result name it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Via {
    /// The client's elicitation form: the client's claim that a person
    /// confirmed, so T1 only.
    Elicitation,
    /// The same claim, answered to an elicitation request the server sent
    /// a client older than 2026-07-28 (#2158): T1 only as well.
    ServerElicitation,
    /// A plan grant a person approved in a terminal.
    Plan,
    /// The person at the TUI an agent is attached to, in its own preview
    /// dialog (#2185): every tier.
    Tui,
}

impl Via {
    /// `confirmed_via`.
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Elicitation => "elicitation",
            Self::ServerElicitation => "server-elicitation",
            Self::Plan => "plan",
            Self::Tui => "tui",
        }
    }

    /// `approved_by`: who stands behind the approval; at the TUI, its OS
    /// user, who is the `principal`.
    pub(crate) fn by(self, principal: &str) -> String {
        match self {
            Self::Elicitation | Self::ServerElicitation => "client".into(),
            Self::Plan => "plan".into(),
            Self::Tui => principal.into(),
        }
    }
}

/// An approver's answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Approval {
    /// Send it.
    Approved(Via),
    /// Ask the client to confirm (an elicitation form), arming a session
    /// for these minutes as well if it isn't armed.
    Ask { arm: Option<u32> },
    /// Refused: nothing is sent.
    Refused {
        reason: &'static str,
        message: String,
    },
}

fn refused(reason: &'static str, message: impl Into<String>) -> Approval {
    Approval::Refused {
        reason,
        message: message.into(),
    }
}

/// Who may approve a change (design §7.3). An approver only decides; the
/// desk checks the level and the preview again before anything is sent.
pub(crate) trait Approver: Send + Sync {
    /// Whether `principal` may make `preview`, whose tier is `tier`.
    fn approve(&self, principal: &str, preview: &Preview, tier: Tier) -> Approval;
}

/// The waiting form of an approver (design §7.3; phase 4 brings it back):
/// it holds the call until a person answers on a channel the server
/// controls, then answers [`Approval::Approved`] or [`Approval::Refused`],
/// never [`Approval::Ask`]. The wait holds no lock; the caller bounds it
/// and may drop it, which withdraws the request.
pub(crate) trait WaitingApprover: Send + Sync {
    /// Whether `principal` may make `preview`, whose tier is `tier`, once
    /// a person has said so.
    fn approve<'a>(
        &'a self,
        principal: &'a str,
        preview: &'a Preview,
        tier: Tier,
    ) -> std::pin::Pin<Box<dyn Future<Output = Approval> + Send + 'a>>;
}

/// Approves nothing: the default, when no other channel is configured.
pub(crate) struct Deny;

impl Approver for Deny {
    fn approve(&self, _: &str, _: &Preview, _: Tier) -> Approval {
        refused("write-not-granted", "this server approves no writes")
    }
}

/// The client's own confirmation, through a form elicitation. The server
/// can't check that a person answered it, so it approves T1 only (the
/// maintainer's decision of 2026-10-25); T2 and T3 wait for a verifiable
/// approver.
pub(crate) struct ClientElicitation {
    /// How a session may be armed.
    pub(crate) arm: ArmMode,
    /// Whether a session is armed now.
    pub(crate) armed: bool,
    /// Whether the client can be asked: it takes form elicitations over
    /// multi round-trip requests (a 2026-07-28 client that declares the
    /// capability), or is an older client that takes the server's
    /// elicitation requests.
    pub(crate) supported: bool,
}

/// The refusal of a change at `tier`, above T1, for why it is there: a
/// client's confirmation can't approve it.
pub(crate) fn needs_verified(tier: Tier, why: Option<&str>) -> Approval {
    let why = why.map_or(String::new(), |why| format!(" ({why})"));
    refused(
        "needs-verified-approver",
        format!(
            "a {tier:?} change{why} needs an approver the server can verify: a plan grant that \
             covers it, or the person at a bacnet TUI this server is attached to; a client's \
             confirmation approves T1 only"
        ),
    )
}

impl Approver for ClientElicitation {
    fn approve(&self, _: &str, preview: &Preview, tier: Tier) -> Approval {
        if tier != Tier::T1 {
            return needs_verified(tier, preview.why);
        }
        self.ask()
    }
}

impl ClientElicitation {
    /// The client's confirmation of a T1 change: asked for, arming a
    /// session as well where the profile lets it, or refused when no
    /// session is armed and none may be, or the client can't be asked.
    pub(crate) fn ask(&self) -> Approval {
        let arm = match (self.armed, self.arm) {
            (true, _) => None,
            (false, ArmMode::Elicit) => Some(DEFAULT_MINUTES),
            (false, ArmMode::Never) => {
                return refused(
                    "not-armed",
                    "no write session is armed, and this profile sets mcp_arm = \"never\": only \
                     a plan grant arms MCP writes on it",
                );
            }
        };
        if !self.supported {
            return refused(
                "elicitation-unsupported",
                "confirming a write needs a client that takes form elicitations (over multi \
                 round-trip requests on 2026-07-28, or as the server's requests before it)",
            );
        }
        Approval::Ask { arm }
    }
}

/// A plan grant's approver: the writes it names, within its budget,
/// counted in `workspace` (whose lock the caller holds) before they go.
pub(crate) struct PlanApprover<'a> {
    pub(crate) plan: &'a PlanGrant,
    pub(crate) writes: &'a Writes,
    pub(crate) workspace: &'a Path,
}

/// The refusal of a write `plan` doesn't cover, if it doesn't: to
/// `target` (an object type and property) on `device` at `priority`,
/// named `label`. A revert is held to the rule of the write it undoes
/// (#2968).
pub(crate) fn outside_plan(
    plan: &PlanGrant,
    (device, target, priority): (u32, (ObjectType, PropertyIdentifier), Option<u8>),
    label: &str,
) -> Option<Approval> {
    if plan.covers(device, target, priority) {
        return None;
    }
    // A property the plan lists on a device it covers, still not covered:
    // its tier comes from the object type, which a plan's names don't
    // single out, or its value is a priority or a place to write or report
    // to, which its ranges don't bound (#2973).
    let left = plan.leaves_to_a_person(device, target);
    let why = match (tiers::reach(target.0, target.1).why(), left) {
        (Some(why), Some(left)) => {
            format!(" ({why}; {left}: a person sends it from the bacnet TUI)")
        }
        _ => String::new(),
    };
    Some(refused(
        "outside-plan",
        format!("{label} is outside the plan grant{why}"),
    ))
}

impl Approver for PlanApprover<'_> {
    fn approve(&self, _: &str, preview: &Preview, _: Tier) -> Approval {
        let outside = preview.items.iter().find_map(|item| {
            let target = (item.spec.object.object_type(), item.spec.property);
            let write = (item.spec.device, target, item.priority);
            outside_plan(self.plan, write, &item.label())
        });
        if let Some(refusal) = outside {
            return refusal;
        }
        let n = u32::try_from(preview.items.len()).unwrap_or(u32::MAX);
        match self.writes.spend(self.plan, n, self.workspace) {
            Ok(()) => Approval::Approved(Via::Plan),
            Err(refusal) => refusal,
        }
    }
}

/// A digest of what a person confirmed: the device's address (#2560), and
/// each write's target, value, pre-image, slot holder, commandability and
/// tier. A target that names its device by instance resolves again on the
/// retry, so a device that moved meanwhile fails the confirmation.
pub(crate) fn preview_digest(preview: &Preview) -> String {
    let items: Vec<Value> = preview
        .items
        .iter()
        .map(|item| {
            json!([
                item.label(),
                hex::encode(&item.value.bytes),
                item.before.as_ref().map(|b| hex::encode(&b.bytes)),
                format!("{:?}", item.occupancy),
                item.commandable,
                item.gate.name(),
            ])
        })
        .collect();
    let canonical = json!([
        preview.device,
        preview.address.to_string(),
        preview.batch,
        preview.gate.name(),
        items
    ]);
    hex::encode(&Sha256::digest(canonical.to_string().as_bytes()))
}

/// The MCP front end as the desk's caller: its level, the fields its
/// records carry, and the approval that must still hold when the request
/// goes.
pub(crate) struct McpCaller<'a> {
    pub(crate) writes: &'a Writes,
    pub(crate) policy: &'a WritePolicy,
    /// How the write was approved; none for a refusal or a revert.
    pub(crate) via: Option<Via>,
    pub(crate) fields: Map<String, Value>,
    /// Where the ids of the entries this write records as `sending` go,
    /// so a call that stops waiting can still name them.
    pub(crate) sending: Option<Sending>,
    /// Set once this caller's `sending` rows were announced.
    announced: AtomicBool,
    /// The front end whose desk this write runs on, lent to it (the
    /// TUI's, #2185): its level, refusal and going are this caller's, and
    /// it hears of the ledger's changes too.
    host: Option<&'a dyn Caller>,
    /// For a revert, what the address the desk finds each entry's device
    /// at is checked against before anything is sent there (#2560).
    reverting: Option<Reverting<'a>>,
}

/// What a revert's entries are checked against where the desk finds their
/// devices: the server's policy, and for an attached revert the address
/// the person confirmed, in its local form.
struct Reverting<'a> {
    policy: &'a crate::Policy,
    confirmed: Option<bacnet_ops::DeviceAddress>,
}

/// The ledger ids a handed-off write has recorded, shared with its call.
pub(crate) type Sending = std::sync::Arc<Mutex<Vec<u64>>>;

impl McpCaller<'_> {
    /// A caller for `writes` under `policy`, approved `via`.
    pub(crate) fn new<'a>(
        writes: &'a Writes,
        policy: &'a WritePolicy,
        via: Option<Via>,
        fields: Map<String, Value>,
    ) -> McpCaller<'a> {
        McpCaller {
            writes,
            policy,
            via,
            fields,
            sending: None,
            announced: AtomicBool::new(false),
            host: None,
            reverting: None,
        }
    }

    /// Whether this caller's write reached the ledger as `sending` (and
    /// was announced), so its settle is announced whatever it leaves.
    pub(crate) fn announced(&self) -> bool {
        self.announced.load(Ordering::Acquire)
    }
}

impl<'a> McpCaller<'a> {
    /// This caller, on the desk `host` lends it.
    pub(crate) fn hosted(mut self, host: &'a dyn Caller) -> Self {
        self.host = Some(host);
        self
    }

    /// This caller, for a revert under `policy`: each entry's device is
    /// checked where the desk finds it, and for an attached revert it must
    /// be at `confirmed` (local form), the address the person confirmed.
    pub(crate) fn reverting(
        mut self,
        policy: &'a crate::Policy,
        confirmed: Option<bacnet_ops::DeviceAddress>,
    ) -> Self {
        self.reverting = Some(Reverting { policy, confirmed });
        self
    }
}

impl Caller for McpCaller<'_> {
    fn level(&self) -> Level {
        match self.host {
            Some(host) => host.level(),
            None => self.writes.level(self.policy),
        }
    }

    fn refusal(&self) -> Option<String> {
        if let Some(host) = self.host {
            return host.refusal();
        }
        match self.via {
            Some(Via::Elicitation | Via::ServerElicitation) if !self.writes.is_armed() => {
                Some("the write session expired before the write went".into())
            }
            Some(Via::Plan)
                if self
                    .policy
                    .plan
                    .as_ref()
                    .is_none_or(|p| self.writes.wall_now() >= p.expires_unix) =>
            {
                Some("the plan grant expired before the write went".into())
            }
            _ => None,
        }
    }

    fn gone(&self) -> bool {
        self.host.is_some_and(|host| host.gone())
    }

    fn going(&self) -> Waiting<'_> {
        match self.host {
            Some(host) => host.going(),
            None => Box::pin(std::future::pending()),
        }
    }

    /// Never, on the TUI's desk too: the server sends no Who-Is but
    /// `bacnet_discover`'s, under its broad-discovery gate, so a revert
    /// reports a device it can't reach without one as not reverted.
    fn may_look(&self) -> bool {
        false
    }

    /// The policy, at each address claiming the entry's device (its
    /// network, local form) and the entry's instance, before anything is
    /// asked there (#2824): a claim on a network the policy leaves out
    /// stops the revert with nothing sent anywhere.
    fn claim_refusal(
        &self,
        entry: &bacnet_tool::safety::ledger::Entry,
        claim: &bacnet_ops::DeviceAddress,
    ) -> Option<String> {
        let reverting = self.reverting.as_ref()?;
        let network = claim.network();
        if !reverting.policy.allows_network(network) {
            return Some(format!(
                "network {network} is not in this server's [mcp] networks"
            ));
        }
        if !reverting.policy.allows_device(entry.device) {
            return Some(format!(
                "device {} is not in this server's [mcp] devices",
                entry.device
            ));
        }
        None
    }

    /// A revert whose device isn't placed (#2824) asks the operator,
    /// naming no address an agent could pick, rather than [`Unsent`]'s own
    /// text, which names the claims for a person to choose from.
    ///
    /// [`Unsent`]: bacnet_tool::safety::Unsent
    fn unsent_text(
        &self,
        entry: &bacnet_tool::safety::ledger::Entry,
        unsent: &bacnet_tool::safety::Unsent,
    ) -> String {
        crate::errors::ToolError::unplaced_revert_text(entry.device, unsent)
            .unwrap_or_else(|| unsent.to_string())
    }

    /// The policy, at the address the desk found (its network, local form)
    /// and the entry's instance; for an attached revert, the address
    /// confirmed. Found once, by the desk, so what is checked is what is
    /// sent to.
    fn revert_refusal(
        &self,
        entry: &bacnet_tool::safety::ledger::Entry,
        at: &bacnet_ops::DeviceAddress,
    ) -> Option<String> {
        let reverting = self.reverting.as_ref()?;
        // A revert is a write (#2968): what approved it must still hold as
        // each one goes, so a session or plan grant that ended since stops
        // the rest, as it stops a write.
        if let Some(why) = self.refusal() {
            return Some(why);
        }
        if let Some(why) = self.claim_refusal(entry, at) {
            return Some(why);
        }
        match &reverting.confirmed {
            Some(confirmed) if confirmed != at => Some(format!(
                "device {} is at {at} now, not at {confirmed} where its revert was confirmed",
                entry.device
            )),
            _ => None,
        }
    }

    /// The TUI's, on its desk; the server's own otherwise. Never a person:
    /// a write or revert for a person only is refused for this caller.
    fn cert_files(&self) -> Option<&CertFiles> {
        match self.host {
            Some(host) => host.cert_files(),
            None => Some(&self.writes.certs),
        }
    }

    fn ledger_changed<'a>(
        &'a self,
        entries: &'a [bacnet_tool::safety::ledger::Entry],
    ) -> Waiting<'a> {
        // The `sending` rows are in the file now: tell the ledger's
        // subscribers, and again once they settle, however they settle.
        self.announced.store(true, Ordering::Release);
        self.writes.signals.ledger_changed();
        if let Some(sending) = &self.sending {
            // Under the workspace's lock, this run's `sending` entries are
            // this write's.
            let ids = entries
                .iter()
                .filter(|e| {
                    e.state == bacnet_tool::safety::ledger::State::Sending
                        && e.run == bacnet_tool::safety::run_id()
                })
                .map(|e| e.id);
            *sending.locked() = ids.collect();
        }
        match self.host {
            Some(host) => host.ledger_changed(entries),
            None => Box::pin(async {}),
        }
    }

    fn fields(&self) -> Map<String, Value> {
        let mut fields = self.fields.clone();
        if let Some(via) = self.via {
            let principal = fields
                .get("principal")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let by = via.by(principal);
            fields.insert("confirmed_via".into(), json!(via.name()));
            fields.insert("approved_by".into(), json!(by));
            if via == Via::Plan
                && let Some(plan) = &self.policy.plan
            {
                fields.insert(
                    "plan".into(),
                    json!({ "reason": plan.reason, "used": self.writes.plan_used(),
                            "max_writes": plan.max_writes }),
                );
            }
        }
        if let Some(reason) = self.writes.reason() {
            fields
                .entry("session_reason")
                .or_insert_with(|| json!(reason));
        }
        fields
    }
}
