//! `bacnet_revert` (#2068): put back the pre-images of this principal's
//! ledger entries, latest write first, through the shared desk.
//!
//! A revert is a write (#2968), so each entry's is approved as
//! `bacnet_write` approves the write that does it, at that write's tier
//! (`plan::undo_gate`, raised off the allow-list as over MCP): on stdio a
//! plan grant that covers it, or for T1 the client's confirmation
//! ([`revert_stdio`](super::revert_stdio)); attached, the person at the
//! TUI. An entry nothing here may approve is left for a person, listed and
//! audited as skipped; so is one for a person only, the strongest group's
//! or a File's contents its device's BACnet/SC ports name ([`raised`],
//! #3117), whoever would confirm it. The others are put back. The desk reads each target
//! first and leaves one changed since its write. Entries another front end
//! or principal wrote are refused. The revert runs on a task of its own
//! under the workspace's lock, so one once started is recorded whatever
//! happens to the call.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use bacnet_tool::safety::certs;
use bacnet_tool::safety::ledger::{Entry, Ledger, Origin};
use bacnet_tool::safety::{FrontEnd, Outcome, Unsent, revert_address, tiers};
use bacnet_transport::port::TransportPort;
use bacnet_types::enums::{ObjectType, PropertyIdentifier};
use serde::Deserialize;
use serde_json::{Map, Value, json};

use super::write::{Peer, Retry, Step};
use super::write_task::{self, hand_off};
use super::{Spec, schema};
use bacnet_ops::DeviceAddress;

use crate::context::{Call, Ctx};
use crate::errors::ToolError;
use crate::writes::McpCaller;
use bacnet_tool::safety::desk::{Caller as _, Undone};

pub(crate) const NAME: &str = "bacnet_revert";

/// The most ledger entries one call may name, as its schema says.
pub(crate) const MAX_ENTRIES: usize = 100;

pub(super) const SPEC: Spec = Spec {
    name: NAME,
    title: "Revert BACnet writes",
    description: "Put back what was there before this agent's writes: name ledger entries (the \
                  ledger_id of bacnet_write's results, or bacnet://ledger), or all of them. A \
                  commandable slot is relinquished (or given back another commander's value); \
                  another property gets its old value. Only this principal's entries. A revert \
                  is a write: each is approved as bacnet_write approves the write that puts the \
                  old value back, at its tier (a plan grant that covers it; for T1, the user's \
                  confirmation through the client, asked once for them all). One neither may \
                  approve, and one in the person-only group, is not reverted here: it stays in \
                  the ledger for a person at the bacnet TUI, listed under skipped with a reason \
                  and counted in left_for_a_person, and isn't an error. Each target is read \
                  first: one changed since the write is left in the ledger, not overwritten.",
    input,
    output,
    idempotent: false,
    open_world: true,
    passive: false,
};

fn input() -> Value {
    schema::input(
        json!({
            "entries": {
                "type": "array",
                "items": { "type": "integer", "minimum": 1 },
                "maxItems": MAX_ENTRIES,
                "description": "Ledger ids to revert",
            },
            "all": {
                "type": "boolean",
                "description": "Revert every entry of this principal's",
            },
        }),
        &[],
    )
}

fn output() -> Value {
    schema::output(json!({
        "results": {
            "type": "array",
            "items": {
                "type": "object",
                "properties": {
                    "ledger_id": { "type": "integer" },
                    "target": { "type": "string" },
                    "outcome": { "type": "object" },
                    "applied": { "type": ["boolean", "null"] },
                    "audit": {
                        "type": "string",
                        "description": "Why the audit log doesn't hold this outcome; left out \
                                        when it does",
                    },
                },
                "required": ["ledger_id", "target", "outcome", "applied"],
            },
        },
        "reverted": { "type": "integer" },
        "left_for_a_person": { "type": "integer" },
        "skipped": {
            "type": "array",
            "items": {
                "type": "object",
                "properties": {
                    "ledger_id": { "type": "integer" },
                    "target": { "type": "string" },
                    "reason": { "type": "string" },
                    "why": { "type": "string" },
                },
                "required": ["ledger_id", "target", "reason", "why"],
            },
        },
        "left": { "type": "integer" },
        "reason": { "type": "string" },
        "message": { "type": "string" },
    }))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Args {
    entries: Option<Vec<u64>>,
    #[serde(default)]
    all: bool,
}

/// `bacnet_revert`'s description on a session attached to the TUI.
pub(super) const ATTACHED: &str = "Put back what was there before this principal's MCP writes \
    (every agent of this OS user's, through the TUI or stdio): name ledger entries (the ledger_id \
    of bacnet_write's results, or bacnet://ledger) on one device, or all of them. The person at \
    the TUI confirms the revert in its preview dialog, at the tier of the writes that put the old \
    values back; the call waits for that answer. Each target is read first: one changed since \
    the write is left in the ledger, not overwritten.";

/// An entry a revert leaves for a person (#2968, #2973): not put back over
/// MCP, with the refusal's reason (`person-only`, or why its approver
/// refused it) and why. It stays in the ledger; nothing was sent for it.
#[derive(Debug, Clone)]
pub(crate) struct Skip {
    pub(crate) entry: Entry,
    pub(crate) reason: &'static str,
    pub(crate) why: String,
}

/// An attached revert waiting for the TUI: the ledger entries it puts
/// back, and those it leaves for a person (#2973).
#[derive(Debug)]
pub(crate) struct Reverting {
    pub(crate) ids: BTreeSet<u64>,
    pub(crate) skipped: Vec<Skip>,
}

/// The entries [`raised`] found for a person only, by ledger id, and why.
pub(crate) type Raised = BTreeMap<u64, &'static str>;

/// `entry` left for a person when it holds a write to the strongest group:
/// bacnet_write never sends one now, but an entry a release before #2973
/// wrote may, and putting its old value back is a write to it too. So is
/// one `raised` names (#3117). Read from the entry's raw identifiers, so
/// one whose object identifier doesn't parse is checked as well.
pub(super) fn held(entry: &Entry, raised: &Raised) -> Option<Skip> {
    let object_type = ObjectType::from_raw(entry.object_type);
    let property = PropertyIdentifier::from_raw(entry.property);
    let why = match tiers::reach(object_type, property).person_only() {
        Some(why) => why,
        None => raised.get(&entry.id).copied()?,
    };
    Some(Skip {
        entry: entry.clone(),
        reason: "person-only",
        why: format!(
            "{}: not reverted over MCP; a person reverts it from the bacnet TUI ({why})",
            entry.label()
        ),
    })
}

/// Which of `entries` put back a File's contents its device's BACnet/SC
/// ports name, or any File's when they can't be learned, and why (#3117):
/// each read where its write went, once the policy allows that address (one
/// it refuses is left to the desk, which refuses it before anything is
/// sent), the server's session remembering what each device named. An
/// entry from before addresses were kept is for a person: nothing here
/// reads a device the policy hasn't seen.
pub(super) async fn raised<'e, T: TransportPort + 'static>(
    ctx: &Ctx<T>,
    entries: impl Iterator<Item = &'e Entry>,
) -> Raised {
    let mut raised = Raised::new();
    let Ok(ops) = ctx.client() else {
        return raised;
    };
    let (client, limits) = (ops.low_level(), ops.limits());
    for entry in entries {
        let (object_type, property) = (ObjectType::from_raw(entry.object_type), entry.property());
        let static_tier = tiers::reach(object_type, property).person_only();
        let Some(file) = entry.object().filter(|_| static_tier.is_none()) else {
            continue;
        };
        if !certs::reached(object_type, property) {
            continue;
        }
        let named = match &entry.address {
            Some(address) => {
                let at = address.clone().localized(client.network_number());
                if ctx.allow(&at, entry.device).is_err() {
                    continue;
                }
                ctx.writes
                    .certs
                    .named(client, limits, &at, entry.device)
                    .await
            }
            None => Err(certs::UNADDRESSED),
        };
        if let Some(why) = certs::judged(file, named.as_deref().map_err(|why| *why)) {
            raised.insert(entry.id, why);
        }
    }
    raised
}

/// The audit record of an entry left for a person: a `revert` with outcome
/// `skipped`, its reason and why. Nothing was sent for it.
pub(super) fn skipped_record(skip: &Skip) -> Value {
    json!({
        "target": skip.entry.label(),
        "ledger_id": skip.entry.id,
        "outcome": { "result": "skipped", "reason": skip.reason, "why": skip.why },
    })
}

/// One audit record for each entry left for a person, written without the
/// workspace's lock (the TUI may hold it).
async fn audit_skipped(
    workspace: &crate::policy::Workspace,
    caller: &McpCaller<'_>,
    skipped: &[Skip],
) {
    if skipped.is_empty() {
        return;
    }
    let context = super::write::context(workspace);
    let audit = match bacnet_tool::safety::audit::Audit::open(&workspace.dir, context) {
        Ok(audit) => audit.written_by(FrontEnd::Mcp, None),
        Err(error) => return tracing::error!("{error}"),
    };
    for skip in skipped {
        let mut record = skipped_record(skip);
        if let Value::Object(map) = &mut record {
            for (key, value) in caller.fields() {
                map.entry(key).or_insert(value);
            }
        }
        if let Err(error) = audit.record(caller.level(), "revert", record).await {
            tracing::error!("{error}");
        }
    }
}

/// An entry this principal wrote through MCP: its writer exactly (#2988).
pub(crate) fn ours(entry: &Entry, principal: &str) -> bool {
    entry.by(&Origin::mcp(principal))
}

/// Run one `bacnet_revert` call: the first, or on stdio the retry with the
/// client's confirmation.
pub(crate) async fn run<T: TransportPort + 'static>(
    ctx: &Arc<Ctx<T>>,
    call: &Call,
    raw: &Map<String, Value>,
    retry: Retry,
    peer: &Peer,
) -> Result<Step, ToolError> {
    let args: Args = serde_json::from_value(Value::Object(raw.clone()))
        .map_err(|e| ToolError::invalid("entries", e.to_string()))?;
    if let Some(ids) = args.entries.as_ref().filter(|i| i.len() > MAX_ENTRIES) {
        return Err(ToolError::invalid(
            "entries",
            format!("at most {MAX_ENTRIES} entries a call; {} given", ids.len()),
        ));
    }
    let wanted: Option<BTreeSet<u64>> = match (&args.entries, args.all) {
        (Some(ids), false) if !ids.is_empty() => Some(ids.iter().copied().collect()),
        (None, true) => None,
        _ => {
            return Err(ToolError::invalid(
                "entries",
                "name the entries to revert, or set all (not both)",
            ));
        }
    };
    let client = ctx.client()?.low_level();
    let workspace =
        ctx.policy.writes.workspace.clone().ok_or_else(|| {
            ToolError::refused("write-not-granted", "no workspace for the ledger")
        })?;
    // Checked before the lock: an entry that isn't this principal's, or a
    // device out of reach, refuses the call with nothing sent. So does a
    // ledger file that can't be used (#2985): nothing is reverted from it.
    let entries = Ledger::open(&workspace.dir)
        .map(|l| l.entries().to_vec())
        .map_err(|error| ToolError::ledger(&error))?;
    if let Some(ids) = &wanted {
        for id in ids {
            match entries.iter().find(|e| e.id == *id) {
                None => {
                    return Err(ToolError::invalid(
                        "entries",
                        format!("no ledger entry {id}"),
                    ));
                }
                Some(entry) if !ours(entry, &ctx.principal) => {
                    return Err(ToolError::refused(
                        "not-yours",
                        format!("ledger entry {id} was written by another front end or principal"),
                    ));
                }
                Some(_) => {}
            }
        }
    }
    // The policy checks a device by its address's network, in its local
    // form, and its instance (#2560). An entry written before addresses
    // were kept is checked where the desk finds its device, as it reverts
    // it (`McpCaller::reverting`): found once, so what is checked is what
    // is sent to.
    let own = client.network_number();
    let chosen = |e: &&Entry| {
        ours(e, &ctx.principal) && wanted.as_ref().is_none_or(|ids| ids.contains(&e.id))
    };
    let unraised = Raised::new();
    for entry in entries
        .iter()
        .filter(chosen)
        .filter(|e| held(e, &unraised).is_none())
    {
        match &entry.address {
            Some(address) => ctx.allow(&address.clone().localized(own), entry.device)?,
            None if !ctx.policy.allows_device(entry.device) => {
                return Err(ToolError::refused(
                    "device-not-allowed",
                    format!(
                        "device {} is not in this server's [mcp] devices",
                        entry.device
                    ),
                ));
            }
            None => {}
        }
    }
    let mut fields = Map::new();
    fields.insert("tool".into(), json!(NAME));
    fields.insert("principal".into(), json!(ctx.principal));
    fields.insert("client".into(), json!({ "claimed_name": peer.name }));
    fields.insert("args_digest".into(), json!(crate::cursor::digest(raw)));
    fields.insert("request_id".into(), json!(peer.request_id));
    let account = Arc::clone(&call.account);
    let sending = write_task::sending();
    if ctx.attached.is_some() {
        // The TUI holds the workspace: the person there confirms the
        // revert, and its desk does it (#2185). An entry for a person only
        // is skipped, audited and reported, left in the ledger for a
        // person, and the others are put back.
        let raised = raised(ctx, entries.iter().filter(chosen)).await;
        let skipped: Vec<Skip> = (entries.iter().filter(chosen))
            .filter_map(|e| held(e, &raised))
            .collect();
        let skipping = McpCaller::new(&ctx.writes, &ctx.policy.writes, None, fields.clone());
        audit_skipped(&workspace, &skipping, &skipped).await;
        let skipping = (workspace, account, sending, fields);
        return attached(ctx, &entries, (wanted, skipped, raised), skipping).await;
    }
    let handoff = (workspace, account, sending, fields);
    super::revert_stdio::run(ctx, (raw, retry, peer), (wanted, &entries), handoff).await
}

/// An attached session's revert: the writes that put the chosen entries'
/// pre-images back, for the TUI to confirm at the tier of the writes they
/// undo. Refused across devices, since the dialog confirms one device; with
/// nothing to put back, nothing is asked and nothing sent.
async fn attached<T: TransportPort + 'static>(
    ctx: &Arc<Ctx<T>>,
    entries: &[Entry],
    (wanted, skipped, raised): (Option<BTreeSet<u64>>, Vec<Skip>, Raised),
    (workspace, account, sending, fields): (
        crate::policy::Workspace,
        Arc<bacnet_ops::limits::Account>,
        crate::writes::Sending,
        Map<String, Value>,
    ),
) -> Result<Step, ToolError> {
    use bacnet_tool::safety::{Gate, Tier};
    // Only entries whose old value is known: the dialog shows each one's
    // revert, and the desk sends exactly those (`write_attached`).
    let chosen: Vec<Entry> = entries
        .iter()
        .filter(|e| {
            ours(e, &ctx.principal)
                && wanted.as_ref().is_none_or(|ids| ids.contains(&e.id))
                && e.undo().is_some()
                && held(e, &raised).is_none()
        })
        .cloned()
        .collect();
    let ids: BTreeSet<u64> = chosen.iter().map(|e| e.id).collect();
    // Where the entries' writes went, found as the desk finds it. One
    // written before #2560 kept no address: its device is where the claims
    // of its instance, each checked against the policy first, answer as it
    // (#2824: a question each, no Who-Is). The job checks the desk finds
    // the same address again (`McpCaller::reverting`).
    let ops = ctx.client()?;
    let client = ops.low_level();
    let first = chosen
        .iter()
        .find(|e| e.address.is_some())
        .or(chosen.first());
    let address = match first {
        Some(entry) => {
            let gate = |claim: &DeviceAddress| match ctx.allow(claim, entry.device) {
                Ok(()) => None,
                Err(ToolError::Refused { message, .. }) => Some(message),
                Err(other) => Some(format!("{other:?}")),
            };
            Some(
                revert_address(client, ops.limits(), entry, false, &gate)
                    .await
                    .map(|to| to.at)
                    .map_err(|unsent| match unsent {
                        // The policy's own refusal, with its reason.
                        Unsent::Withheld { at, why } => ctx
                            .allow(&at, entry.device)
                            .err()
                            .unwrap_or(ToolError::Failed(why)),
                        unsent => unplaced(entry, unsent),
                    })?,
            )
        }
        None => None,
    };
    let own = client.network_number();
    let preview = address
        .as_ref()
        .and_then(|address| bacnet_tool::safety::plan::undo_preview(&chosen, address, own));
    match preview {
        Some(mut preview) if !preview.items.is_empty() => {
            // The planner's tier, never blocked here: `undo_preview` plans
            // as `dangerous`, since a priority 6 entry was written so, and
            // its revert is T3 at that priority. Over MCP a write with no
            // priority off the allow-list is T3, and so is undoing one.
            let planned = match preview.gate {
                Gate::Allowed(tier) => tier,
                Gate::Blocked(_) => Tier::T3,
            };
            let tier = super::write::over_mcp(&mut preview, planned);
            preview.gate = Gate::Allowed(tier);
            let reverting = Reverting { ids, skipped };
            Ok(Step::Wait(
                Box::new(preview),
                tier,
                Some(Box::new(reverting)),
            ))
        }
        None if !chosen.is_empty() => Err(ToolError::refused(
            "several-devices",
            "attached to the TUI, a revert goes to one device at a time: name the entries of \
             one device",
        )),
        // Nothing to put back: no prompt, and no job, so nothing unconfirmed
        // can be sent, whatever entry holds these ids by then. Each is
        // reported from the ledger as read; one for a person as skipped.
        _ => {
            let left = entries.iter().filter(|e| ours(e, &ctx.principal)).count();
            let unknown = Outcome::NotSent(bacnet_tool::safety::desk::UNKNOWN_PRE_IMAGE.into());
            let done: Vec<Undone> = entries
                .iter()
                .filter(|e| {
                    ours(e, &ctx.principal)
                        && wanted.as_ref().is_none_or(|ids| ids.contains(&e.id))
                        && held(e, &raised).is_none()
                })
                .map(|e| Undone {
                    entry: e.clone(),
                    outcome: unknown.clone(),
                    audit: None,
                })
                .collect();
            let work = async move { body(&done, &skipped, left) };
            Ok(Step::Sending(hand_off(
                ctx, workspace, account, sending, fields, work,
            )))
        }
    }
}

/// Why an attached revert of `entry` can't be put to the person: the
/// device can't be placed without a Who-Is, or an entry from before
/// addresses names an instance two addresses may be, or one that didn't
/// answer as it, refused asking the operator (#2824). Nothing was sent.
fn unplaced(entry: &Entry, unsent: Unsent) -> ToolError {
    if let Some(refused) = ToolError::unplaced_revert(entry.device, &unsent) {
        return refused;
    }
    match unsent {
        Unsent::NotLooking { device } => ToolError::UnknownDevice {
            // Its address, or for an entry from before addresses its instance.
            device: match entry.address {
                Some(_) => device,
                None => entry.device.to_string(),
            },
            hint: format!(
                "this server sends no Who-Is to find the device of ledger entry {}: call \
                 bacnet_discover first",
                entry.id
            ),
        },
        other => ToolError::Failed(other.to_string()),
    }
}

/// The result: each entry's outcome, how many were put back, the entries
/// left for a person (#2968, #2973) and how many of this principal's are
/// left; an error result when an entry it tried wasn't put back. An entry
/// left for a person isn't a failure: it stays in the ledger, and a later
/// revert reports it again.
pub(super) fn body(done: &[Undone], skipped: &[Skip], left: usize) -> Result<Value, ToolError> {
    let results: Vec<Value> = done
        .iter()
        .map(|undone| {
            let result = json!({
                "ledger_id": undone.entry.id,
                "target": undone.entry.label(),
                "outcome": undone.outcome.json(),
                "applied": undone.outcome.applied(),
            });
            write_task::with_audit(result, undone.audit.as_deref())
        })
        .collect();
    let skipped: Vec<Value> = skipped
        .iter()
        .map(|skip| {
            let entry = &skip.entry;
            json!({ "ledger_id": entry.id, "target": entry.label(), "reason": skip.reason,
                    "why": skip.why })
        })
        .collect();
    let reverted = done
        .iter()
        .filter(|undone| undone.outcome.applied() == Some(true))
        .count();
    let mut body = json!({
        "results": results,
        "reverted": reverted,
        "left_for_a_person": skipped.len(),
        "skipped": skipped,
        "left": left,
    });
    let ended = |how| done.iter().any(|undone| undone.outcome.applied() == how);
    if ended(None) || ended(Some(false)) {
        body["error"] = json!(if ended(None) { "timeout" } else { "failed" });
        return Err(ToolError::Write(body));
    }
    Ok(body)
}
