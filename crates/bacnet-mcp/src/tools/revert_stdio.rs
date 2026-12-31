//! `bacnet_revert` on stdio (#2968). A revert is a write, so each entry's
//! is approved as `bacnet_write` approves the write that puts its old value
//! back. Its tier is that write's ([`plan::undo_gate`]: object type,
//! property and priority, the slot counted as ours), raised to T3 off the
//! allow-list as any write over MCP is. A plan grant in force covers an
//! entry by the rule it covers that write by, and counts it against its
//! budget. Without one, the client confirms the T1 entries, asked once for
//! them all (`input_required`, the state sealed for this tool), as for a
//! T1 write, armed session and all; the rest need a verified approver.
//!
//! An entry nothing here may approve is left for a person: listed under
//! `skipped` with the approver's reason, audited, and kept in the ledger.
//! So is one for a person only ([`held`]), with `person-only`, before any
//! approver is asked.
//! The others go through the desk on a task of its own, under the
//! workspace's lock, where the entries are sorted again as the ledger holds
//! them then; the desk reads each target before it writes.

use std::collections::BTreeSet;
use std::sync::Arc;

use bacnet_ops::limits::Account;
use bacnet_ops::target::AddressStyle;
use bacnet_tool::safety::desk::STALE;
use bacnet_tool::safety::ledger::Entry;
use bacnet_tool::safety::{Gate, Tier, plan, text};
use bacnet_transport::port::TransportPort;
use bacnet_types::enums::ObjectType;
use bacnet_types::hex;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use super::revert::{NAME, Raised, Skip, body, held, ours, raised, skipped_record};
use super::write::{self, Peer, Retry, Step};
use super::write_task::{hand_off, open};
use crate::context::Ctx;
use crate::errors::ToolError;
use crate::policy::{PlanGrant, Workspace};
use crate::untrusted::on_a_line;
use crate::writes::{
    Approval, ClientElicitation, McpCaller, Sending, Via, needs_verified, outside_plan,
};

/// Why a T1 entry is left when the revert asked nothing: the ledger gained
/// it after the call looked.
const UNASKED: &str = "this revert wasn't confirmed: the entry was written after the call \
                       looked, so nothing asked for it; call bacnet_revert again";

/// How a stdio revert's entries were approved.
enum How {
    /// By the plan grant in force: the entries it covers, counted.
    Plan,
    /// By the client, `via` a form or the server's request: the T1 entries
    /// whose digest it confirmed, arming a session for `arm` minutes too.
    Confirmed {
        digest: String,
        via: Via,
        arm: Option<u32>,
    },
    /// Not at all: T1 entries are left too, for the client's refusal
    /// (reason and why) when it couldn't be asked.
    Unasked(Option<(&'static str, String)>),
}

/// A revert's entries, by what may approve them.
#[derive(Default)]
struct Sorted {
    /// What the approver at hand may put back: the entries the plan
    /// covers, or with none the T1 ones a client may confirm.
    approvable: Vec<Entry>,
    /// Entries with nothing to put back: the desk reports each, sending
    /// nothing.
    unknown: Vec<Entry>,
    /// Entries left for a person.
    skipped: Vec<Skip>,
}

impl Sorted {
    /// Leave every approvable entry for a person as well, for `reason`
    /// and why.
    fn leave_all(&mut self, (reason, why): (&'static str, String)) {
        for entry in self.approvable.drain(..) {
            let why = why.clone();
            self.skipped.push(Skip { entry, reason, why });
        }
    }
}

/// The tier of `entry`'s revert over MCP, and why when above T1; `None`
/// when there is nothing to put back. Never blocked: the revert is
/// planned as `dangerous`, so a priority 6 entry's is T3, which nothing
/// here approves either way.
fn tier(entry: &Entry) -> Option<(Tier, Option<&'static str>)> {
    let (gate, why) = plan::undo_gate(entry)?;
    let planned = match gate {
        Gate::Allowed(tier) => tier,
        Gate::Blocked(_) => Tier::T3,
    };
    let object_type = ObjectType::from_raw(entry.object_type);
    match write::raised(object_type, entry.property()) {
        Some(raised) if planned < Tier::T3 => Some((Tier::T3, Some(raised))),
        _ => Some((planned, why)),
    }
}

/// Sort the `chosen` ones of `entries` (oldest first): those for a person
/// only (the strongest group, and those `raised`) left for a person, then
/// each by its revert's tier, against `plan` when one is in force: what it
/// covers, or with none T1.
fn sort(
    entries: &[Entry],
    chosen: impl Fn(&Entry) -> bool,
    plan: Option<&PlanGrant>,
    raised: &Raised,
) -> Sorted {
    let mut sorted = Sorted::default();
    for entry in entries.iter().filter(|e| chosen(e)) {
        if let Some(skip) = held(entry, raised) {
            sorted.skipped.push(skip);
            continue;
        }
        let Some((tier, why)) = tier(entry) else {
            sorted.unknown.push(entry.clone());
            continue;
        };
        let refusal = match plan {
            Some(plan) => {
                let target = (ObjectType::from_raw(entry.object_type), entry.property());
                outside_plan(plan, (entry.device, target, entry.priority), &entry.label())
            }
            None if tier == Tier::T1 => None,
            None => Some(needs_verified(tier, why)),
        };
        match refusal {
            Some(Approval::Refused { reason, message }) => sorted.skipped.push(Skip {
                entry: entry.clone(),
                reason,
                why: message,
            }),
            _ => sorted.approvable.push(entry.clone()),
        }
    }
    sorted
}

/// A digest of the entries a client confirms putting back, in the order
/// the confirmation lists them and the desk sends them, newest first
/// ([`Entry::revert_order`], #3050): each one's id, sequence number,
/// target, address, what its write left and what puts the old value back.
/// An entry that moved in that order since (its target written again) is
/// another digest, so the revert is stale rather than sent in an order the
/// client wasn't shown.
fn digest(entries: &[Entry]) -> String {
    let items: Vec<Value> = newest_first(entries)
        .into_iter()
        .map(|e| {
            json!([
                e.id,
                e.seq,
                e.label(),
                e.address.as_ref().map(ToString::to_string),
                hex::encode(&e.written.bytes),
                e.undo().map(|undo| hex::encode(&undo.bytes)),
            ])
        })
        .collect();
    hex::encode(&Sha256::digest(Value::Array(items).to_string().as_bytes()))
}

/// `entries` as the desk reverts them: newest first.
fn newest_first(entries: &[Entry]) -> Vec<&Entry> {
    let mut sorted: Vec<&Entry> = entries.iter().collect();
    sorted.sort_by_key(|entry| entry.revert_order());
    sorted
}

/// What the client is asked to confirm: each entry's revert, newest first
/// as the desk sends them ([`Entry::revert_order`], #3050), its target at
/// its address (as the link writes it, `style`), then the value its write
/// left and the one put back, a labelled line each ([`text::pair`],
/// #3002). Values came from devices, so are cleaned; a change whose two
/// values show alike here though their bytes differ says so before them.
fn message(entries: &[Entry], style: AddressStyle) -> String {
    let mut message = String::from(
        "Confirm this T1 revert, a WriteProperty for each change, newest first as listed: put \
         back what these writes replaced. Each target is read first, and one that no longer \
         holds the value written is left:\n",
    );
    for entry in newest_first(entries) {
        let at = entry
            .address
            .as_ref()
            .map_or_else(|| "where it is found".into(), |at| at.styled(style));
        let undo = entry.undo();
        let shown = |text: &str| on_a_line(text, text::REVERT[0].len());
        message.push_str(&format!("- {} at {at}\n", entry.label()));
        if (undo.as_ref()).is_some_and(|undo| text::differs_unshown(&entry.written, undo, shown)) {
            message.push_str(&format!("  note: {}\n", text::DIFFERS_UNSHOWN));
        }
        let to = undo.as_ref().map_or("?", |undo| undo.text.as_str());
        let values = [entry.written.text.as_str(), to];
        for line in text::pair(text::REVERT, values, on_a_line) {
            message.push_str(&line);
            message.push('\n');
        }
    }
    message.push_str("Values are as the ledger's bytes read.");
    message
}

/// Run a stdio `bacnet_revert` (#2968): on a retry, with the client's
/// confirmation; under a plan grant in force; otherwise ask the client to
/// confirm the T1 entries, or with none it may (or none at all), put back
/// nothing that needs approving. The `chosen` entries are this
/// principal's of `entries`, all or those `wanted`.
pub(super) async fn run<T: TransportPort + 'static>(
    ctx: &Arc<Ctx<T>>,
    (raw, retry, peer): (&Map<String, Value>, Retry, &Peer),
    (wanted, entries): (Option<BTreeSet<u64>>, &[Entry]),
    (workspace, account, sending, fields): (Workspace, Arc<Account>, Sending, Map<String, Value>),
) -> Result<Step, ToolError> {
    let how = if retry.state.is_some() {
        let refusing = McpCaller::new(&ctx.writes, &ctx.policy.writes, None, fields.clone());
        let (state, via) = write::redeem(ctx, (NAME, "revert"), &refusing, raw, retry).await?;
        How::Confirmed {
            digest: state.preview,
            via,
            arm: state.arm,
        }
    } else if ctx.writes.plan(&ctx.policy.writes).is_some() {
        How::Plan
    } else {
        let chosen = |e: &Entry| {
            ours(e, &ctx.principal) && wanted.as_ref().is_none_or(|ids| ids.contains(&e.id))
        };
        let raised = raised(ctx, entries.iter().filter(|e| chosen(e))).await;
        let sorted = sort(entries, chosen, None, &raised);
        let approver = ClientElicitation {
            arm: ctx.policy.writes.arm,
            armed: ctx.writes.is_armed(),
            supported: peer.form || peer.session.is_some(),
        };
        if sorted.approvable.is_empty() {
            How::Unasked(None)
        } else {
            match approver.ask() {
                Approval::Ask { arm } => {
                    let good_until = ctx.writes.sealer.good_until();
                    let args = crate::cursor::digest(raw);
                    let confirmed = digest(&sorted.approvable);
                    let state = ctx
                        .writes
                        .sealer
                        .seal(&ctx.principal, NAME, args, confirmed, arm);
                    let style = ctx.client()?.address_style();
                    let ask = write::form(message(&sorted.approvable, style), arm, state);
                    return Ok(Step::Ask(ask, good_until));
                }
                Approval::Refused { reason, message } => How::Unasked(Some((reason, message))),
                // `ask` never approves by itself; were it to, nothing
                // would go unconfirmed.
                Approval::Approved(_) => How::Unasked(None),
            }
        }
    };
    let work = task(
        Arc::clone(ctx),
        workspace.clone(),
        wanted,
        fields.clone(),
        how,
    );
    Ok(Step::Sending(hand_off(
        ctx, workspace, account, sending, fields, work,
    )))
}

/// The revert's work, under the workspace's lock: sort the entries again
/// as the ledger holds them now, settle what `how` approves, record each
/// entry left for a person, and put the rest back through the desk.
async fn task<T: TransportPort + 'static>(
    ctx: Arc<Ctx<T>>,
    workspace: Workspace,
    wanted: Option<BTreeSet<u64>>,
    fields: Map<String, Value>,
    how: How,
) -> Result<Value, ToolError> {
    let client = ctx.client()?;
    let refusing = McpCaller::new(&ctx.writes, &ctx.policy.writes, None, fields.clone());
    let mut desk = open(&ctx, &workspace, &refusing).await?;
    let principal = ctx.principal.clone();
    let chosen =
        |e: &Entry| ours(e, &principal) && wanted.as_ref().is_none_or(|ids| ids.contains(&e.id));
    let entries = desk.entries();
    // Read again as the ledger holds them now, the session remembering
    // each device's Files: the same answer, but for an entry written since.
    let raised = raised(&ctx, entries.iter().filter(|e| chosen(e))).await;
    let (via, sorted) = match how {
        How::Plan => match ctx.writes.plan(&ctx.policy.writes) {
            // The grant ended after the call looked: each entry is left,
            // and recorded so, as when its budget runs out.
            None => {
                let mut sorted = sort(&entries, chosen, None, &raised);
                sorted.leave_all(("plan-spent", "the plan grant ended".into()));
                (None, sorted)
            }
            Some(plan) => {
                let mut sorted = sort(&entries, chosen, Some(plan), &raised);
                // Counted under the workspace's lock, which `desk` holds,
                // before anything is sent, as a planned write is.
                let n = u32::try_from(sorted.approvable.len()).unwrap_or(u32::MAX);
                if n > 0
                    && let Err(Approval::Refused { reason, message }) =
                        ctx.writes.spend(plan, n, &workspace.dir)
                {
                    sorted.leave_all((reason, message));
                }
                (Some(Via::Plan), sorted)
            }
        },
        How::Confirmed {
            digest: confirmed,
            via,
            arm,
        } => {
            let sorted = sort(&entries, chosen, None, &raised);
            if digest(&sorted.approvable) != confirmed {
                let detail = "the entries confirmed have changed";
                let fields = json!({ "why": "stale", "detail": detail });
                desk.record(&refusing, "declined", fields).await;
                let message = format!("{STALE}: {detail}; nothing was sent");
                return Err(ToolError::refused("stale", message));
            }
            if let Some(minutes) = arm {
                ctx.writes.arm(minutes, None);
                let arming =
                    McpCaller::new(&ctx.writes, &ctx.policy.writes, Some(via), fields.clone());
                let fields = json!({ "minutes": minutes, "reason": null });
                desk.record(&arming, "arm", fields).await;
            }
            (Some(via), sorted)
        }
        How::Unasked(refusal) => {
            let mut sorted = sort(&entries, chosen, None, &raised);
            sorted.leave_all(refusal.unwrap_or(("unconfirmed", UNASKED.into())));
            (None, sorted)
        }
    };
    for skip in &sorted.skipped {
        desk.record(&refusing, "revert", skipped_record(skip)).await;
    }
    let caller =
        McpCaller::new(&ctx.writes, &ctx.policy.writes, via, fields).reverting(&ctx.policy, None);
    let send: BTreeSet<u64> = sorted
        .approvable
        .iter()
        .chain(&sorted.unknown)
        .map(|e| e.id)
        .collect();
    let before = desk.entries();
    let (low, limits) = (client.low_level(), client.limits());
    let done = desk
        .revert(low, limits, &caller, |e| send.contains(&e.id))
        .await;
    // An entry the desk couldn't reach without a Who-Is is among `done`,
    // not reverted, with why: MCP's caller never looks.
    ctx.writes.signals.ledger_settled(&before, &desk, false);
    let left = desk
        .entries()
        .iter()
        .filter(|e| ours(e, &principal))
        .count();
    body(&done, &sorted.skipped, left)
}

#[cfg(test)]
#[path = "revert_stdio_tests.rs"]
mod tests;
