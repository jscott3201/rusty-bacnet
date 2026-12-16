//! The client half of a write, shared by the TUI's write worker and the MCP
//! server (#2068): read what a write needs and plan it, send a confirmed
//! preview through the ledger and the audit log, and revert ledger entries.
//!
//! A [`Desk`] holds a workspace's ledger, its audit log and its lock. The
//! TUI opens one for its whole session; the MCP server opens one around
//! each write and lets it go after, so the TUI can take the workspace when
//! the agent is idle. The front end says who it is, what level it is at
//! and when it has gone through a [`Caller`]; the desk checks the level
//! again before it sends anything.
//!
//! Nothing goes out that the ledger and the audit log couldn't record
//! first (#2969): a write or a revert whose `sending` record can't be
//! written isn't sent, and the ledger is left as it was.
//!
//! Sending never watches for the caller going away once a request is out:
//! a write already sent always gets its outcome into the ledger and the
//! audit log, even if nobody hears of it. Should that last record fail, the
//! result says so ([`Sent::audit`]), since nothing can call the write back.
//!
//! A write goes by its [`WriteSpec::address`] (#2560): its pre-images are
//! read there, its turn is taken at that address's gate, its requests go
//! there and its ledger entry keeps it, so a write is never planned at one
//! device and sent to another, even when another device claims the same
//! instance meanwhile. Nor is it sent once the address is another
//! device's: the turn is refused when the discovery table's row there
//! claims another instance, and a local address with no row is asked which
//! device it is first ([`Unsent`]).

use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::sync::atomic::AtomicBool;

use bacnet_client::client::BACnetClient;
use bacnet_transport::port::TransportPort;
use serde_json::{Map, Value, json};

use super::FrontEnd;
use super::audit::{Audit, Context, utc_now};
use super::ledger::{COVERED, Entry, Ledger, OpenError, Origin, Place};
use super::lock::{Marker, WorkspaceLock, lock, serving};
use super::place::{Asked, Unsent, revert_address, turn, turn_asking};
use super::plan::{self, PRE_READ, PreRead};
use super::send::{item_json, send, write_property};
use super::{Gate, Level, Outcome, Planned, Preview, Stored, WriteSpec, run_id};
use bacnet_ops::DeviceAddress;
use bacnet_ops::client::Wanted;
use bacnet_ops::limits::RequestLimits;
use bacnet_ops::raw::{Halt, Reader, failed_locally, unreachable};

/// Why a passive session refuses anything that transmits.
pub const PASSIVE: &str = "passive session: nothing is transmitted";

/// Why a stale preview is not sent.
pub const STALE: &str = "changed since preview, review again";

/// Why writes weren't planned (#2979): what they needed couldn't be read,
/// or the planner refused them. A one-shot command exits as refused only
/// for the second; the TUI and the MCP server show either as its text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unplanned {
    /// A read the plan needed failed, or the caller went before it ended.
    Unread(String),
    /// The planner refused the writes as asked: a relinquish of a value
    /// without a priority array, a value the property can't take, one
    /// target twice in a batch, and the like.
    Refused(String),
}

impl std::fmt::Display for Unplanned {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unread(why) | Self::Refused(why) => f.write_str(why),
        }
    }
}

impl std::error::Error for Unplanned {}

impl From<Unplanned> for String {
    fn from(unplanned: Unplanned) -> Self {
        unplanned.to_string()
    }
}

/// Why revert leaves an entry whose old value wasn't read before the write.
pub const UNKNOWN_PRE_IMAGE: &str = "the old value is unknown (not read before the write, or not \
     one the ledger can load), so there is nothing to put back";

/// Why revert leaves an entry whose target, read first, holds neither what
/// the write put there nor the old value (#2968): another writer changed
/// it since, or the device keeps the value otherwise than it was written.
pub const CHANGED: &str = "the target no longer holds the value written: putting the old value \
     back would overwrite what it holds now, so nothing was sent and the entry stays; a fresh \
     write puts the old value back, confirmed at that write's own tier";

/// The start of why revert leaves an entry that another writer's entry for
/// the same target, written after it, stands in the way of (#2988): the
/// writer and that entry follow ([`Ledger::later`]).
pub const OVERTAKEN: &str = "changed by someone else since";

/// Why revert leaves `entry` while `later`, another writer's entry for its
/// target written after it, is in the ledger: the old value would put back
/// what was there before that writer's change too. Nothing is sent, not
/// even a read. The ledger matches entries by device instance, not
/// address, so the message names that entry's own target and address.
fn overtaken(later: &Entry) -> String {
    format!(
        "{OVERTAKEN}: {} wrote {} {} after this change (ledger entry {}); putting the old value \
         back would undo their change too, so nothing was sent and the entry stays until \
         theirs is reverted",
        later.origin.who(),
        later.label(),
        written_at(later),
        later.id
    )
}

/// The start of why revert leaves an entry that a later entry for the same
/// device instance, object and property stands in the way of, its own
/// writer's or anyone's: reverts go newest first (#2988). That entry, its
/// target and its address follow ([`Ledger::newer`]).
pub const NEWER_FIRST: &str =
    "a later change for the same device instance, object and property is still in effect";

/// Why revert leaves `entry` while `newer`, an entry over its target
/// written after it, is in the ledger. Nothing is sent, not even a read.
fn newer_first(newer: &Entry) -> String {
    format!(
        "{NEWER_FIRST}: ledger entry {}, {} {}; putting this change's old value back would undo \
         it too, so nothing was sent and the entry stays until that one is reverted",
        newer.id,
        newer.label(),
        written_at(newer)
    )
}

/// Where `entry` was written, for a message: at its address, or by its
/// device instance alone for an entry kept without one.
fn written_at(entry: &Entry) -> String {
    match &entry.address {
        Some(address) => format!("at {address}"),
        None => "by device instance alone".into(),
    }
}

/// Why a request isn't sent once the caller has gone.
pub const ENDED: &str = "the session ended first";

/// A future the desk waits on, boxed so a [`Caller`] stays object-safe and
/// a write can run on a task of its own.
pub type Waiting<'a> = Pin<Box<dyn Future<Output = ()> + Send + 'a>>;

/// The front end a desk works for: its level, the fields its records
/// carry, and whether it is still there.
pub trait Caller: Sync {
    /// The session's level now.
    fn level(&self) -> Level;

    /// Why a write may not go out now, if it may not: checked before the
    /// pre-image is read and again just before sending (the session may
    /// have expired during the read). The desk checks the ledger itself.
    fn refusal(&self) -> Option<String>;

    /// Fields every audit record of this caller carries (the TUI's
    /// session reason; MCP's tool, client and approval). A record's own
    /// field of the same name wins.
    fn fields(&self) -> Map<String, Value> {
        Map::new()
    }

    /// True once the caller has gone (the TUI's session ended).
    fn gone(&self) -> bool {
        false
    }

    /// Resolves when the caller goes: a pre-image read stops then.
    fn going(&self) -> Waiting<'_> {
        Box::pin(std::future::pending())
    }

    /// The ledger changed: written as `sending`, before the request goes.
    fn ledger_changed<'a>(&'a self, _entries: &'a [Entry]) -> Waiting<'a> {
        Box::pin(async {})
    }

    /// Whether a revert may send a Who-Is to find a device the discovery
    /// table can't place: a routed address with no row, or an entry kept
    /// without an address whose instance no row claims. Every caller says:
    /// the TUI may; MCP never sends one, so its reverts report such an
    /// entry as not reverted, with why.
    fn may_look(&self) -> bool;

    /// Why the device of a revert's `entry` may not be asked anything at
    /// `claim`, if it may not: each address claiming its instance (for an
    /// entry kept without an address), or the entry's own address, passes
    /// this before any question or Who-Is goes there (#2824), and one
    /// refused stops the revert with nothing sent. MCP checks its policy.
    fn claim_refusal(&self, _entry: &Entry, _claim: &DeviceAddress) -> Option<String> {
        None
    }

    /// The text of a revert of `entry` not sent for `unsent`, its device
    /// not placed: [`Unsent`]'s own by default, which may name addresses
    /// for a person to choose from. MCP asks the operator instead, naming
    /// none an agent could pick (#2824).
    fn unsent_text(&self, _entry: &Entry, unsent: &Unsent) -> String {
        unsent.to_string()
    }

    /// Why the revert of `entry` may not go to `at`, if it may not: `at` is
    /// where the desk found the entry's device, in its local form, settled
    /// before anything is sent there (an identity read included). MCP
    /// checks its policy here, and for an attached revert that `at` is the
    /// address the person confirmed.
    fn revert_refusal(&self, _entry: &Entry, _at: &DeviceAddress) -> Option<String> {
        None
    }
}

/// One write's result: its target, outcome, and the ledger entry that
/// keeps its pre-image (none when the write put the pre-image back, was
/// refused, or an entry for the whole array covers it).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sent {
    /// `device 100 analog-output 1 present-value @8`.
    pub label: String,
    /// How it ended.
    pub outcome: Outcome,
    /// The ledger entry, while it is in effect.
    pub entry: Option<u64>,
    /// Why the audit log doesn't hold this outcome, when recording it there
    /// failed (#2969). The outcome stands all the same: a write already
    /// sent isn't undone for it.
    pub audit: Option<String>,
}

impl Sent {
    /// One line for a person: [`Outcome::describe`], and that the audit log
    /// doesn't hold it when it doesn't.
    pub fn describe(&self) -> String {
        let outcome = self.outcome.describe();
        match &self.audit {
            None => outcome,
            Some(why) => format!("{outcome}; not recorded in the audit log: {why}"),
        }
    }
}

/// One entry's revert ([`Desk::revert`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Undone {
    /// The entry, as the ledger held it when the revert came to it.
    pub entry: Entry,
    /// How putting its old value back ended; [`Outcome::Ack`] took the
    /// entry out of the ledger.
    pub outcome: Outcome,
    /// Why the audit log doesn't hold this outcome, as [`Sent::audit`].
    pub audit: Option<String>,
}

impl From<Undone> for Sent {
    /// The revert as the write it is, for a front end that shows both.
    fn from(undone: Undone) -> Self {
        let held = undone.outcome.applied() != Some(true);
        Self {
            label: undone.entry.label(),
            entry: held.then_some(undone.entry.id),
            outcome: undone.outcome,
            audit: undone.audit,
        }
    }
}

/// A workspace's ledger, audit log and lock.
pub struct Desk {
    ledger: Option<Ledger>,
    audit: Option<Audit>,
    _lock: Option<WorkspaceLock>,
    /// A one-shot write's hold on the profile ([`serving`]).
    _serving: Option<Marker>,
    /// Why there is no ledger to write to.
    missing: String,
    /// The ledger file's own error, when that is why (#2985).
    refused: Option<OpenError>,
    /// Whose front end the ledger's entries and the audit records name.
    origin: Origin,
}

/// Why a desk without a workspace can't write.
pub const NO_WORKSPACE: &str =
    "write sessions need a profile: its workspace holds the ledger and the audit log";

impl Desk {
    /// Open `workspace`'s audit log, then take its lock and open its
    /// ledger, for `origin`'s front end; the one-shot CLI's first takes the
    /// profile's serving marker ([`serving`]), since its transport is the
    /// one a session on the profile (a TUI's, a server's) has up, idle or
    /// not (#2979). Without a workspace, when another process holds the
    /// lock (or the marker), or when the ledger file can't be read
    /// or is refused (#2985), the desk has no ledger and
    /// [`missing`](Self::missing) says why; the audit log is still open.
    /// Without a ledger it records no write, so it sends none and never
    /// writes over a refused file, and it lets the lock go.
    pub fn open(workspace: Option<&Path>, context: Context, origin: Origin) -> Self {
        let mut desk = Self {
            ledger: None,
            audit: None,
            _lock: None,
            _serving: None,
            missing: String::new(),
            refused: None,
            origin: origin.clone(),
        };
        let Some(dir) = workspace else {
            desk.missing = NO_WORKSPACE.into();
            return desk;
        };
        match Audit::open(dir, context) {
            Ok(audit) => {
                desk.audit =
                    Some(audit.written_by(origin.front_end.clone(), origin.principal.clone()));
            }
            Err(error) => {
                tracing::error!("{error}");
                desk.missing = error;
                return desk;
            }
        }
        // The one-shot's hold on the profile first, so that a write racing
        // a running server's never takes the lock the server's write needs.
        let to_itself = match origin.front_end {
            FrontEnd::Cli => match serving(dir, &origin.front_end) {
                Ok(marker) => Some(marker),
                Err(error) => {
                    tracing::warn!("{error}");
                    desk.missing = error;
                    return desk;
                }
            },
            _ => None,
        };
        let front_end = origin.front_end.name().to_string();
        let held = match lock(dir, &front_end) {
            Ok(held) => held,
            Err(error) => {
                tracing::warn!("{error}");
                desk.missing = error;
                return desk;
            }
        };
        match Ledger::open(dir) {
            Ok(ledger) => {
                desk._lock = Some(held);
                desk._serving = to_itself;
                desk.ledger = Some(ledger);
            }
            Err(error) => {
                tracing::error!("{error}");
                desk.missing = error.to_string();
                desk.refused = Some(error);
            }
        }
        desk
    }

    /// Work for `origin`'s front end until set back, returning the origin
    /// it had: the entries the ledger records and the audit records name
    /// it. The TUI lends its desk so to an attached agent's writes
    /// (#2185), which are then the agent's to revert.
    pub fn set_origin(&mut self, origin: Origin) -> Origin {
        if let Some(audit) = self.audit.take() {
            let audit = audit.written_by(origin.front_end.clone(), origin.principal.clone());
            self.audit = Some(audit);
        }
        std::mem::replace(&mut self.origin, origin)
    }

    /// The ledger, while this desk holds the workspace.
    pub fn ledger(&self) -> Option<&Ledger> {
        self.ledger.as_ref()
    }

    /// Flag every entry as kept on exit and save the ledger; false when
    /// there is no ledger or it couldn't be saved. The caller records it.
    pub fn keep_all(&mut self) -> bool {
        match &mut self.ledger {
            Some(ledger) => {
                ledger.keep_all();
                self.save()
            }
            None => false,
        }
    }

    /// The ledger's entries, oldest first; none without a ledger.
    pub fn entries(&self) -> Vec<Entry> {
        self.ledger
            .as_ref()
            .map(|ledger| ledger.entries().to_vec())
            .unwrap_or_default()
    }

    /// Why there is no ledger: no workspace, the audit log couldn't be
    /// opened, another process holds the lock, or the ledger file couldn't
    /// be read or was refused.
    pub fn missing(&self) -> Option<&str> {
        self.ledger.is_none().then_some(self.missing.as_str())
    }

    /// The ledger file's error, when the desk has no ledger because the
    /// file couldn't be read or was refused (#2985).
    pub fn ledger_error(&self) -> Option<&OpenError> {
        self.refused.as_ref()
    }

    /// Append an audit record for `caller`, with its fields; a failure is
    /// logged, never fatal.
    pub async fn record(&self, caller: &dyn Caller, event: &str, fields: Value) {
        if self.audit.is_some() {
            let _ = self.recorded(caller, event, fields).await;
        }
    }

    /// [`record`](Self::record), saying why when the record wasn't
    /// written: the desk has no audit log ([`missing`](Self::missing) says
    /// why), or writing it failed. For a caller with no log to report to.
    pub async fn try_record(
        &self,
        caller: &dyn Caller,
        event: &str,
        mut fields: Value,
    ) -> Result<(), String> {
        let Some(audit) = &self.audit else {
            return Err(format!("no audit log is open: {}", self.missing));
        };
        if let Value::Object(map) = &mut fields {
            for (key, value) in caller.fields() {
                map.entry(key).or_insert(value);
            }
        }
        audit.record(caller.level(), event, fields).await
    }

    /// Save the ledger; false (and logged) when that failed.
    pub fn save(&self) -> bool {
        let Some(ledger) = &self.ledger else {
            return false;
        };
        let saved = ledger.save();
        if let Err(error) = &saved {
            tracing::error!("{error}");
        }
        saved.is_ok()
    }

    /// Entries left mid-request with no writer: their outcome is unknown.
    /// A writer in flight holds the workspace's lock, which this desk
    /// holds, so every `sending` entry is one whose session ended or whose
    /// task failed before the answer, in this run or an earlier one.
    pub async fn settle_abandoned(&mut self, caller: &dyn Caller) {
        let Some(ledger) = &mut self.ledger else {
            return;
        };
        let settled = ledger.settle_abandoned();
        if settled.is_empty() {
            return;
        }
        self.save();
        for entry in settled {
            let fields = json!({
                "target": entry.label(),
                "priority": entry.priority,
                "outcome": { "result": "unknown", "why": "session ended" },
            });
            self.record(caller, "unknown", fields).await;
        }
    }

    /// Why a confirmed preview may not be sent, checked here again whatever
    /// the front end decided: the caller's refusal, no ledger, a blocked
    /// change, priority 6 without `dangerous`, or a batch naming a target
    /// twice.
    pub fn write_refusal(
        &self,
        caller: &dyn Caller,
        preview: &Preview,
        dangerous: bool,
    ) -> Option<String> {
        if let Some(why) = caller.refusal() {
            return Some(why);
        }
        if let Some(why) = self.missing() {
            return Some(why.to_string());
        }
        if let Gate::Blocked(why) = &preview.gate {
            return Some(why.clone());
        }
        let six = preview.items.iter().any(|i| i.priority == Some(6));
        if six && !dangerous {
            return Some(plan::PRIORITY_6.into());
        }
        if preview.batch {
            let specs: Vec<&WriteSpec> = preview.items.iter().map(|i| &i.spec).collect();
            return plan::repeated_target(&specs);
        }
        None
    }

    /// Read what `specs` need and plan them, the slots this desk's writer
    /// holds in the ledger counted as ours. Stops once the caller goes.
    pub async fn prepare<T: TransportPort + 'static>(
        &self,
        client: &BACnetClient<T>,
        rate: &RequestLimits,
        caller: &dyn Caller,
        specs: &[WriteSpec],
        batch: bool,
        dangerous: bool,
    ) -> Result<Preview, Unplanned> {
        let ledger = self.ledger.as_ref().map(|ledger| (ledger, &self.origin));
        prepare(client, rate, caller, specs, batch, dangerous, ledger).await
    }

    /// Record every write of `preview` as not sent, and why.
    pub async fn not_sent(&self, caller: &dyn Caller, preview: &Preview, why: &str) -> Vec<Sent> {
        let outcome = Outcome::NotSent(why.into());
        let mut sent = Vec::with_capacity(preview.items.len());
        for item in &preview.items {
            let recorded = self
                .audit_write(caller, preview, item, "write", Some(&outcome))
                .await;
            sent.push(Sent {
                label: item.label(),
                outcome: outcome.clone(),
                entry: None,
                audit: recorded.err(),
            });
        }
        sent
    }

    /// The writes `ids` of `preview`, recorded in the ledger just now, don't
    /// go after all: put the ledger back as `backup` has it, file and all,
    /// and record each write as not sent, for `why`.
    async fn withdraw(
        &mut self,
        caller: &dyn Caller,
        preview: &Preview,
        (ids, backup): (&[u64], &[Entry]),
        why: &str,
    ) -> Vec<Sent> {
        if let Some(ledger) = &mut self.ledger {
            for id in ids {
                ledger.finish(*id, Some(false), backup);
            }
        }
        // The file holds the `sending` rows, or may (a save can fail only at
        // the directory sync): put it back too, so it doesn't claim a write
        // that never went. Should this save fail before its rename, the next
        // holder of the lock settles those rows as unknown.
        self.save();
        self.not_sent(caller, preview, why).await
    }

    /// Send a confirmed preview and record each outcome: read the targets
    /// again first (a preview that no longer matches is not sent, and is
    /// recorded as declined, stale), then the ledger, then the request.
    pub async fn execute<T: TransportPort + 'static>(
        &mut self,
        client: &BACnetClient<T>,
        rate: &RequestLimits,
        caller: &dyn Caller,
        preview: &Preview,
        dangerous: bool,
    ) -> Vec<Sent> {
        if caller.gone() {
            // The session ended before this was sent: record it, send nothing.
            return self.not_sent(caller, preview, ENDED).await;
        }
        let specs: Vec<WriteSpec> = preview.items.iter().map(|i| i.spec.clone()).collect();
        let fresh = self
            .prepare(client, rate, caller, &specs, preview.batch, dangerous)
            .await;
        if !fresh.as_ref().is_ok_and(|fresh| preview.unchanged(fresh)) {
            let items: Vec<Value> = preview.items.iter().map(item_json).collect();
            let detail = fresh
                .err()
                .map_or_else(|| "the pre-image changed".into(), String::from);
            let fields = json!({ "items": items, "why": "stale", "detail": detail });
            self.record(caller, "declined", fields).await;
            return preview
                .items
                .iter()
                .map(|item| Sent {
                    label: item.label(),
                    outcome: Outcome::NotSent(STALE.into()),
                    entry: None,
                    audit: None,
                })
                .collect();
        }
        self.commit(client, rate, caller, preview).await
    }

    /// Send `preview`, read just now, through the ledger and the audit
    /// log: check the caller again (the session may have expired during
    /// the read), record each write as `sending` in both (nothing goes out
    /// that either couldn't record first, #2969: one that can't be leaves
    /// the whole preview unsent and the ledger as it was), send, then settle
    /// and record each outcome. [`execute`](Self::execute) reads the targets again first; a
    /// front end that has just read them calls this directly.
    pub async fn commit<T: TransportPort + 'static>(
        &mut self,
        client: &BACnetClient<T>,
        rate: &RequestLimits,
        caller: &dyn Caller,
        preview: &Preview,
    ) -> Vec<Sent> {
        if let Some(why) = caller.refusal() {
            // The session expired or was disarmed during the re-read.
            return self.not_sent(caller, preview, &why).await;
        }
        let ledger = self.ledger.as_ref();
        let place = place(client, ledger, &preview.address, preview.device).await;
        let Some(ledger) = &mut self.ledger else {
            return Vec::new();
        };
        let backup = ledger.entries().to_vec();
        let at = utc_now();
        let writer = &self.origin;
        let ids: Vec<u64> = preview
            .items
            .iter()
            .map(|item| ledger.begin(item, run_id(), &at, place, writer))
            .collect();
        // Nothing goes out that the ledger couldn't record first, nor
        // anything it couldn't load again (#2985).
        if let Err(error) = ledger.save_recorded() {
            tracing::error!("{error}");
            let why = format!("the ledger could not be saved: {error}");
            let recorded = (ids.as_slice(), backup.as_slice());
            return self.withdraw(caller, preview, recorded, &why).await;
        }
        // Nor that the audit log couldn't: every write of the preview is in
        // it before any goes (#2969).
        for item in &preview.items {
            let recorded = self
                .audit_write(caller, preview, item, "sending", None)
                .await;
            if let Err(error) = recorded {
                let why = format!("it could not be recorded first: {error}");
                let recorded = (ids.as_slice(), backup.as_slice());
                return self.withdraw(caller, preview, recorded, &why).await;
            }
        }
        // By now the write is on disk in both the ledger and the audit log.
        caller.ledger_changed(&self.entries()).await;
        // One turn at the device for the preview's writes, sent one after
        // another (#1791), at the address they were planned at. With no
        // route to it, or another device there now, none is sent.
        let outcomes = match turn(client, rate, &preview.address, preview.device).await {
            Ok(held) => {
                let outcomes = send(client, preview).await;
                drop(held);
                outcomes
            }
            Err(error) => vec![Outcome::NotSent(error.to_string()); preview.items.len()],
        };
        let mut unrecorded = Vec::with_capacity(outcomes.len());
        for ((item, id), outcome) in preview.items.iter().zip(&ids).zip(&outcomes) {
            if let Some(ledger) = &mut self.ledger {
                ledger.finish(*id, outcome.applied(), &backup);
                if *id == COVERED && outcome.applied() == Some(true) {
                    ledger.covered(item, place, &self.origin);
                }
            }
            let event = if item.relinquishes() {
                "relinquish"
            } else {
                "write"
            };
            let recorded = self
                .audit_write(caller, preview, item, event, Some(outcome))
                .await;
            unrecorded.push(recorded.err());
        }
        self.save();
        let held = |id: &u64| {
            self.ledger
                .as_ref()
                .is_some_and(|l| l.entries().iter().any(|e| e.id == *id))
        };
        preview
            .items
            .iter()
            .zip(ids)
            .zip(outcomes)
            .zip(unrecorded)
            .map(|(((item, id), outcome), audit)| Sent {
                label: item.label(),
                outcome,
                entry: held(&id).then_some(id),
                audit,
            })
            .collect()
    }

    /// One write's audit record: `sending`, before it goes, carries no
    /// `outcome` yet. A failure is logged, and returned.
    async fn audit_write(
        &self,
        caller: &dyn Caller,
        preview: &Preview,
        item: &Planned,
        event: &str,
        outcome: Option<&Outcome>,
    ) -> Result<(), String> {
        let mut fields = item_json(item);
        if let Value::Object(map) = &mut fields {
            map.insert("service".into(), json!(preview.service()));
            map.insert("tier".into(), json!(preview.gate.name()));
            if let Some(outcome) = outcome {
                map.insert("outcome".into(), outcome.json());
            }
        }
        self.recorded(caller, event, fields).await
    }

    /// [`try_record`](Self::try_record), its failure logged too.
    async fn recorded(
        &self,
        caller: &dyn Caller,
        event: &str,
        fields: Value,
    ) -> Result<(), String> {
        let recorded = self.try_record(caller, event, fields).await;
        if let Err(error) = &recorded {
            tracing::error!("{error}");
        }
        recorded
    }

    /// Undo the entries `chosen` picks, latest write first, each recorded
    /// before it goes (as `sending`: one that can't be isn't sent, and its
    /// entry stays, #2969) and again with its outcome. An entry undone
    /// leaves the ledger. One that
    /// another writer's later entry for its target stands in the way of
    /// ([`Ledger::later`]) is left, with nothing sent ([`OVERTAKEN`]), and
    /// so is one a later entry of its own writer does ([`NEWER_FIRST`]).
    pub async fn revert<T: TransportPort + 'static>(
        &mut self,
        client: &BACnetClient<T>,
        rate: &RequestLimits,
        caller: &dyn Caller,
        chosen: impl Fn(&Entry) -> bool,
    ) -> Vec<Undone> {
        let entries: Vec<Entry> = self
            .ledger
            .as_ref()
            .map(Ledger::newest_first)
            .unwrap_or_default()
            .into_iter()
            .filter(|entry| chosen(entry))
            .collect();
        let mut done = Vec::with_capacity(entries.len());
        // One identity read per address with no row, for all the entries.
        let mut asked = Asked::default();
        for entry in entries {
            // Asked of the ledger as it stands now: an entry reverted just
            // before, newest first, no longer stands in the way (#2988).
            // Another writer's is named first: that change is theirs.
            let waits = self.ledger.as_ref().and_then(|l| {
                l.later(&entry)
                    .map(overtaken)
                    .or_else(|| l.newer(&entry).map(newer_first))
            });
            let outcome = match (entry.undo(), waits) {
                _ if caller.gone() => Outcome::NotSent(ENDED.into()),
                (None, _) => Outcome::NotSent(UNKNOWN_PRE_IMAGE.into()),
                (Some(_), Some(why)) => Outcome::NotSent(why),
                (Some(undo), None) => {
                    self.revert_entry(client, rate, caller, (&entry, undo), &mut asked)
                        .await
                }
            };
            if outcome.applied() == Some(true) {
                if let Some(ledger) = &mut self.ledger {
                    ledger.remove(entry.id);
                }
                self.save();
            }
            let mut fields = revert_json(&entry);
            fields["outcome"] = outcome.json();
            let audit = self.recorded(caller, "revert", fields).await.err();
            done.push(Undone {
                entry,
                outcome,
                audit,
            });
        }
        done
    }

    /// Put `undo` back for `entry`: find where its device is, let the caller
    /// refuse that address, take the turn there (asking a local address with no
    /// row which device it is, once per address in `asked`), read the target in
    /// that turn (#2968: one that holds neither what the entry wrote nor the old
    /// value was changed by someone since, and is left), record that the write
    /// goes (one that can't be recorded doesn't, #2969), then write.
    async fn revert_entry<T: TransportPort + 'static>(
        &self,
        client: &BACnetClient<T>,
        rate: &RequestLimits,
        caller: &dyn Caller,
        (entry, undo): (&Entry, Stored),
        asked: &mut Asked,
    ) -> Outcome {
        let Some(object) = entry.object() else {
            return Outcome::NotSent(UNKNOWN_PRE_IMAGE.into());
        };
        let gate = |claim: &DeviceAddress| caller.claim_refusal(entry, claim);
        let at = match revert_address(client, rate, entry, caller.may_look(), &gate).await {
            Ok(at) => at,
            Err(unsent) => return Outcome::NotSent(caller.unsent_text(entry, &unsent)),
        };
        if let Some(why) = caller.revert_refusal(entry, &at) {
            return Outcome::NotSent(why);
        }
        let held = match turn_asking(client, rate, &at, entry.device, asked).await {
            Ok(held) => held,
            Err(error) => return Outcome::NotSent(error.to_string()),
        };
        if let Some(why) = super::undo::changed(client, &at, (entry, object), &undo).await {
            return Outcome::NotSent(why);
        }
        let recorded = self.recorded(caller, "sending", revert_json(entry)).await;
        if let Err(error) = recorded {
            return Outcome::NotSent(format!(
                "it could not be recorded first, so the entry stays: {error}"
            ));
        }
        let target = (object, entry.property(), entry.index);
        let result = write_property(client, &at, target, undo.bytes, entry.priority).await;
        drop(held);
        Outcome::of(&result)
    }
}

/// The audit fields of `entry`'s revert, its outcome apart.
fn revert_json(entry: &Entry) -> Value {
    json!({
        "ledger_id": entry.id,
        "target": entry.label(),
        "address": entry.address.as_ref().map(ToString::to_string),
        "service": "WriteProperty",
        "priority": entry.priority,
        "params": { "value": entry.undo().map(|u| u.text) },
        "pre_image": { "written": entry.written.text },
    })
}

/// Read what `specs` need and plan them, the slots the writer `ledger`
/// names holds there counted as ours (a front end without the workspace's
/// lock reads the file); another writer's are another commander's (#2988).
/// Every spec names one device at one address, where the pre-images are
/// read. Stops once the caller goes.
pub async fn prepare<T: TransportPort + 'static>(
    client: &BACnetClient<T>,
    rate: &RequestLimits,
    caller: &dyn Caller,
    specs: &[WriteSpec],
    batch: bool,
    dangerous: bool,
    ledger: Option<(&Ledger, &Origin)>,
) -> Result<Preview, Unplanned> {
    let refused = |why: &str| Unplanned::Refused(why.into());
    let first = specs.first().ok_or_else(|| refused("nothing to write"))?;
    let (address, device) = (&first.address, first.device);
    if specs
        .iter()
        .any(|spec| spec.device != device || spec.address != *address)
    {
        return Err(refused("a batch goes to one device"));
    }
    let cancel = AtomicBool::new(false);
    let mut reader = Reader {
        client,
        device: address.clone(),
        instance: Some(device),
        rate,
        cancel: &cancel,
        rpm: true,
    };
    let mut reads = Vec::with_capacity(specs.len());
    for spec in specs {
        let mut wanted = PRE_READ.to_vec();
        if !wanted.contains(&spec.property) && spec.index.is_none() {
            wanted.push(spec.property);
        }
        let read = tokio::select! {
            biased;
            () = caller.going() => return Err(Unplanned::Unread("the session ended".into())),
            read = reader.properties(spec.object, Wanted::List(&wanted)) => read,
        };
        let rows = match read {
            Ok((rows, _)) => rows,
            Err(Halt::Device(error)) => {
                return Err(Unplanned::Unread(format!(
                    "reading {}: {error}",
                    spec.object
                )));
            }
            Err(Halt::Cancelled) => return Err(Unplanned::Unread("cancelled".into())),
        };
        // An indexed write's pre-image is its element, read alone.
        // Index 0 (a resize) has no pre-image to read.
        let element = match spec.index {
            None | Some(0) => None,
            Some(index) => {
                let read = tokio::select! {
                    biased;
                    () = caller.going() => return Err(Unplanned::Unread("the session ended".into())),
                    read = reader.rp(spec.object, spec.property, Some(index)) => read,
                };
                Some(match read {
                    Ok(bytes) => Ok(bytes),
                    Err(Halt::Device(error)) if unreachable(&error) || failed_locally(&error) => {
                        return Err(Unplanned::Unread(format!(
                            "reading {}: {error}",
                            spec.object
                        )));
                    }
                    Err(Halt::Device(error)) => Err(error.to_string()),
                    Err(Halt::Cancelled) => return Err(Unplanned::Unread("cancelled".into())),
                })
            }
        };
        reads.push(PreRead { rows, element });
    }
    let place = place(client, ledger.map(|(l, _)| l), address, device).await;
    let ours = |spec: &WriteSpec, priority, now: &[u8]| {
        ledger.is_some_and(|(l, writer)| l.owns(spec, priority, now, place, writer))
    };
    plan::preview(specs, &reads, ours, dangerous, batch).map_err(Unplanned::Refused)
}

/// How `ledger` places a write to the device `device` at `address` among
/// its entries: the client's own network's number, and whether the entries
/// kept without an address for `device` (written before #2560) are the
/// device at `address`. They are only when the discovery table's one claim
/// to the instance is there, where their revert would go too; two claims,
/// or one elsewhere, keep them apart (see [`Ledger::begin`]). Sends
/// nothing.
async fn place<T: TransportPort + 'static>(
    client: &BACnetClient<T>,
    ledger: Option<&Ledger>,
    address: &DeviceAddress,
    device: u32,
) -> Place {
    let own = client.network_number();
    let unaddressed = ledger.is_some_and(|l| l.has_unaddressed(device))
        && DeviceAddress::claiming(client, device)
            .await
            .is_ok_and(|at| at.localized(own) == address.clone().localized(own));
    Place { own, unaddressed }
}

#[cfg(test)]
#[path = "desk_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "desk_address_tests.rs"]
mod address_tests;
