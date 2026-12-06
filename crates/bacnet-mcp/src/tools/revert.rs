//! `bacnet_revert` (#2068): put back the pre-images of this principal's
//! ledger entries, latest write first, through the shared desk.
//!
//! As in the TUI, reverting needs no armed session and no prompt: it only
//! undoes changes this principal made, each kept in the ledger with what
//! was there before. Entries another front end or principal wrote are
//! refused. It runs on a task of its own under the workspace's lock, so a
//! revert once started is recorded whatever happens to the call.

use std::collections::BTreeSet;
use std::sync::Arc;

use bacnet_tool::safety::ledger::{Entry, Ledger};
use bacnet_tool::safety::{FrontEnd, Outcome, Unsent, revert_address, tiers};
use bacnet_transport::port::TransportPort;
use bacnet_types::enums::{ObjectType, PropertyIdentifier};
use serde::Deserialize;
use serde_json::{Map, Value, json};

use super::write::{Peer, Step};
use super::write_task::{self, hand_off, open};
use super::{Spec, schema};
use bacnet_ops::DeviceAddress;

use crate::context::{Call, Ctx};
use crate::errors::ToolError;
use crate::writes::McpCaller;

pub(crate) const NAME: &str = "bacnet_revert";

pub(super) const SPEC: Spec = Spec {
    name: NAME,
    title: "Revert BACnet writes",
    description: "Put back what was there before this agent's writes: name ledger entries (the \
                  ledger_id of bacnet_write's results, or bacnet://ledger), or all of them. A \
                  commandable slot is relinquished (or given back another commander's value); \
                  another property gets its old value. Only this principal's entries.",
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
                "maxItems": 100,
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
                },
                "required": ["ledger_id", "target", "outcome", "applied"],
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
    the TUI confirms the revert in its preview dialog, at the tier of the writes it undoes; the \
    call waits for that answer.";

/// An attached revert waiting for the TUI: the ledger entries it puts
/// back, and those it leaves, each with why (#2973).
#[derive(Debug)]
pub(crate) struct Reverting {
    pub(crate) ids: BTreeSet<u64>,
    pub(crate) skipped: Vec<(Entry, Outcome)>,
}

/// Why `entry` is not put back over MCP, when it holds a write to the
/// strongest group: bacnet_write never sends one now, but an entry a
/// release before #2973 wrote may, and putting its old value back is a
/// write to it too. Read from the entry's raw identifiers, so one whose
/// object identifier doesn't parse is checked as well.
fn held(entry: &Entry) -> Option<Outcome> {
    let object_type = ObjectType::from_raw(entry.object_type);
    let property = PropertyIdentifier::from_raw(entry.property);
    let why = tiers::reach(object_type, property).person_only()?;
    Some(Outcome::NotSent(super::write::person_only_text(
        &entry.label(),
        why,
    )))
}

/// An entry this principal wrote through MCP.
pub(super) fn ours(entry: &Entry, principal: &str) -> bool {
    entry.origin.front_end == FrontEnd::Mcp && entry.origin.principal.as_deref() == Some(principal)
}

/// Run one `bacnet_revert` call.
pub(crate) async fn run<T: TransportPort + 'static>(
    ctx: &Arc<Ctx<T>>,
    call: &Call,
    raw: &Map<String, Value>,
    peer: &Peer,
) -> Result<Step, ToolError> {
    let args: Args = serde_json::from_value(Value::Object(raw.clone()))
        .map_err(|e| ToolError::invalid("entries", e.to_string()))?;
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
    // device out of reach, refuses the call with nothing sent.
    let entries = Ledger::open(&workspace.dir)
        .map(|l| l.entries().to_vec())
        .unwrap_or_default();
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
    // An entry for the strongest group is skipped and reported, and the
    // others are put back.
    let skipped: Vec<(Entry, Outcome)> = entries
        .iter()
        .filter(chosen)
        .filter_map(|e| held(e).map(|outcome| (e.clone(), outcome)))
        .collect();
    for entry in entries.iter().filter(chosen).filter(|e| held(e).is_none()) {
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
        // revert, and its desk does it (#2185).
        let skipping = (workspace, account, sending, fields);
        return attached(ctx, &entries, (wanted, skipped), skipping).await;
    }
    let work = {
        let ctx = Arc::clone(ctx);
        let workspace = workspace.clone();
        let fields = fields.clone();
        async move {
            let client = ctx.client()?;
            let caller = McpCaller::new(&ctx.writes, &ctx.policy.writes, None, fields)
                .reverting(&ctx.policy, None);
            let mut desk = open(&ctx, &workspace, &caller).await?;
            let principal = ctx.principal.clone();
            let before = desk.entries();
            let mut done = desk
                .revert(client.low_level(), client.limits(), &caller, |entry| {
                    ours(entry, &principal)
                        && wanted.as_ref().is_none_or(|ids| ids.contains(&entry.id))
                        && held(entry).is_none()
                })
                .await;
            done.extend(skipped);
            // An entry the desk couldn't reach without a Who-Is is among
            // `done`, not reverted, with why: MCP's caller never looks.
            ctx.writes.signals.ledger_settled(&before, &desk, false);
            let left = desk
                .entries()
                .iter()
                .filter(|e| ours(e, &principal))
                .count();
            body(&done, left)
        }
    };
    Ok(Step::Sending(hand_off(
        ctx, workspace, account, sending, fields, work,
    )))
}

/// An attached session's revert: the writes that put the chosen entries'
/// pre-images back, for the TUI to confirm at the tier of the writes they
/// undo. Refused across devices, since the dialog confirms one device; with
/// nothing to put back, nothing is asked and nothing sent.
async fn attached<T: TransportPort + 'static>(
    ctx: &Arc<Ctx<T>>,
    entries: &[Entry],
    (wanted, skipped): (Option<BTreeSet<u64>>, Vec<(Entry, Outcome)>),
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
                && held(e).is_none()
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
        // reported from the ledger as read.
        _ => {
            let left = entries.iter().filter(|e| ours(e, &ctx.principal)).count();
            let unknown = || Outcome::NotSent(bacnet_tool::safety::desk::UNKNOWN_PRE_IMAGE.into());
            let done: Vec<(Entry, Outcome)> = entries
                .iter()
                .filter(|e| {
                    ours(e, &ctx.principal) && wanted.as_ref().is_none_or(|ids| ids.contains(&e.id))
                })
                .map(|e| (e.clone(), held(e).unwrap_or_else(unknown)))
                .collect();
            let work = async move { body(&done, left) };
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

/// The result: each entry's outcome, and how many of this principal's are
/// left; an error result when not every entry was put back.
pub(super) fn body(done: &[(Entry, Outcome)], left: usize) -> Result<Value, ToolError> {
    let results: Vec<Value> = done
        .iter()
        .map(|(entry, outcome)| {
            json!({
                "ledger_id": entry.id,
                "target": entry.label(),
                "outcome": outcome.json(),
                "applied": outcome.applied(),
            })
        })
        .collect();
    let mut body = json!({ "results": results, "left": left });
    if done.iter().any(|(_, o)| o.applied() != Some(true)) {
        body["error"] = json!(if done.iter().any(|(_, o)| o.applied().is_none()) {
            "timeout"
        } else {
            "failed"
        });
        return Err(ToolError::Write(body));
    }
    Ok(body)
}
