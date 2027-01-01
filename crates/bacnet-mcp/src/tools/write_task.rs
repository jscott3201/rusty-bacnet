//! The part of a write that runs on a task of its own (#2068, design
//! §7.4): a confirmed retry, a planned write or a revert, from the
//! workspace's lock to the settled ledger. A call cancelled or out of time
//! only stops waiting: the task goes on to send, settle and record. The
//! tasks are tracked on the server, and a shutdown waits for them, at most
//! one call's budget plus its grace (45 s by default), before it stops; a
//! task still running then is dropped with the runtime, and the next
//! holder of the workspace's lock settles its `sending` entries as
//! unknown. A task that panics has them settled at once.

use std::sync::{Arc, Mutex};

use bacnet_ops::limits::{Account, charged};
use bacnet_tool::safety::desk::{Desk, STALE, Sent, Unplanned};
use bacnet_tool::safety::ledger::Origin;
use bacnet_tool::safety::{Gate, Outcome, Preview, WriteSpec};
use bacnet_transport::port::TransportPort;
use bacnet_types::sync::MutexExt;
use serde_json::{Map, Value, json};
use tokio::task::JoinHandle;

use super::write::{Args, blocked, context, for_a_person, items, over_mcp, raise, unrecordable};
use crate::context::Ctx;
use crate::errors::ToolError;
use crate::policy::Workspace;
use crate::writes::seal::State;
use crate::writes::{Approval, Approver, McpCaller, PlanApprover, Sending, Via, preview_digest};

/// A write handed to its task: the task, and the ledger ids it has
/// recorded as `sending` so far.
pub(crate) struct Handoff {
    pub(crate) task: JoinHandle<Result<Value, ToolError>>,
    pub(crate) sending: Sending,
}

impl Handoff {
    /// The answer for a call that stopped waiting: the write may or may
    /// not have gone, so no retry is suggested; the ledger will say.
    pub(crate) fn pending(&self) -> ToolError {
        let ids = self.sending.locked().clone();
        if ids.is_empty() {
            // Not in the ledger yet, so not sent yet; it may still go.
            return ToolError::Write(json!({
                "error": "pending",
                "sent": false,
                "ledger_ids": ids,
                "ledger": "bacnet://ledger",
                "message": "the write was handed to its own task and nothing has been sent yet; \
                            it may still be sent, and bacnet://ledger will show it (do not retry \
                            it)",
            }));
        }
        ToolError::Write(json!({
            "error": "pending",
            "applied": "unknown",
            "ledger_ids": ids,
            "ledger": "bacnet://ledger",
            "message": "the write was handed to its own task and is still running: it may or \
                        may not have been sent; bacnet://ledger shows its entries as they settle \
                        (do not retry it)",
        }))
    }
}

/// Run `work` on a task of its own, tracked by the server, charged to
/// `account`. If it panics, the workspace's `sending` entries are settled
/// as unknown, audited with the call's `fields`.
pub(crate) fn hand_off<T, F>(
    ctx: &Arc<Ctx<T>>,
    workspace: Workspace,
    account: Arc<Account>,
    sending: Sending,
    fields: Map<String, Value>,
    work: F,
) -> Handoff
where
    T: TransportPort + 'static,
    F: Future<Output = Result<Value, ToolError>> + Send + 'static,
{
    let ctx = Arc::clone(ctx);
    let tracker = ctx.handoffs.clone();
    let task = tracker.spawn(async move {
        match tokio::spawn(charged(account, work)).await {
            Ok(result) => result,
            Err(failed) => {
                tracing::error!("a write task failed: {failed}");
                // Its desk, and the lock, went with it. Whoever takes the
                // lock next settles what it left `sending`: this, unless
                // another front end got there first and did it already.
                let caller = McpCaller::new(&ctx.writes, &ctx.policy.writes, None, fields);
                let origin = Origin::mcp(ctx.principal.clone());
                let mut desk = Desk::open(Some(&workspace.dir), context(&workspace), origin);
                let before = desk.entries();
                desk.settle_abandoned(&caller).await;
                ctx.writes.signals.ledger_settled(&before, &desk, false);
                Err(ToolError::Failed(format!(
                    "the write task failed: {failed}"
                )))
            }
        }
    });
    Handoff { task, sending }
}

/// A new place for a write's `sending` ids.
pub(crate) fn sending() -> Sending {
    Arc::new(Mutex::new(Vec::new()))
}

/// The retry: the client confirmed, `via` a form or the server's own
/// elicitation request. Read again under the lock, refuse a stale
/// preview, arm if asked, send.
pub(crate) async fn confirmed<T: TransportPort + 'static>(
    ctx: Arc<Ctx<T>>,
    workspace: Workspace,
    (specs, args): (Vec<WriteSpec>, Args),
    (state, via): (State, Via),
    fields: Map<String, Value>,
    sending: Sending,
) -> Result<Value, ToolError> {
    let client = ctx.client()?;
    let mut caller = McpCaller::new(&ctx.writes, &ctx.policy.writes, Some(via), fields);
    caller.sending = Some(sending);
    let mut desk = open(&ctx, &workspace, &caller).await?;
    let fresh = desk
        .prepare_again(
            client.low_level(),
            client.limits(),
            &caller,
            &specs,
            args.batch,
            false,
        )
        .await;
    let fresh = match fresh {
        Ok(fresh) if preview_digest(&fresh) == state.preview => fresh,
        other => {
            // The digest covers the address as well as the pre-images.
            let detail = other.err().map_or_else(
                || "the device's address, a pre-image or a slot holder is not as previewed".into(),
                String::from,
            );
            let fields = json!({ "why": "stale", "detail": detail });
            desk.record(&caller, "declined", fields).await;
            return Err(ToolError::refused("stale", format!("{STALE}: {detail}")));
        }
    };
    if let Some(error) = for_a_person(&fresh) {
        desk_refusal(&desk, &caller, &error, &fresh).await;
        return Err(error);
    }
    if let Some(minutes) = state.arm {
        ctx.writes.arm(minutes, args.reason.clone());
        let fields = json!({ "minutes": minutes, "reason": args.reason });
        desk.record(&caller, "arm", fields).await;
    }
    let before = desk.entries();
    let sent = desk
        .commit(client.low_level(), client.limits(), &caller, &fresh)
        .await;
    ctx.writes
        .signals
        .ledger_settled(&before, &desk, caller.announced());
    outcome(fresh.device, via, &ctx.principal, sent)
}

/// A write under a plan grant: everything under the workspace's lock,
/// with no prompt.
pub(crate) async fn planned<T: TransportPort + 'static>(
    ctx: Arc<Ctx<T>>,
    workspace: Workspace,
    specs: Vec<WriteSpec>,
    args: Args,
    fields: Map<String, Value>,
    sending: Sending,
) -> Result<Value, ToolError> {
    let client = ctx.client()?;
    let refusing = McpCaller::new(&ctx.writes, &ctx.policy.writes, None, fields.clone());
    let mut desk = open(&ctx, &workspace, &refusing).await?;
    let prepared = desk
        .prepare(
            client.low_level(),
            client.limits(),
            &refusing,
            &specs,
            args.batch,
            false,
        )
        .await;
    let mut preview = match prepared {
        Ok(preview) => preview,
        Err(Unplanned::Unrecordable { mut preview, why }) => {
            raise(&mut preview);
            desk.not_sent(&refusing, &preview, &why).await;
            return Err(unrecordable(&why));
        }
        Err(unplanned) => return Err(ToolError::Failed(unplanned.into())),
    };
    // No plan grant covers a write for a person only (#3117).
    if let Some(error) = for_a_person(&preview) {
        desk_refusal(&desk, &refusing, &error, &preview).await;
        return Err(error);
    }
    let tier = match preview.gate.clone() {
        Gate::Allowed(tier) => over_mcp(&mut preview, tier),
        Gate::Blocked(why) => {
            let error = blocked(&preview, &why);
            desk_refusal(&desk, &refusing, &error, &preview).await;
            return Err(error);
        }
    };
    let Some(plan) = ctx.writes.plan(&ctx.policy.writes) else {
        let error = ToolError::refused("plan-spent", "the plan grant ended");
        desk_refusal(&desk, &refusing, &error, &preview).await;
        return Err(error);
    };
    // Counted under the workspace's lock, which `desk` holds, before
    // `commit` sends anything.
    let approver = PlanApprover {
        plan,
        writes: &ctx.writes,
        workspace: &workspace.dir,
    };
    if let Approval::Refused { reason, message } = approver.approve(&ctx.principal, &preview, tier)
    {
        let error = ToolError::refused(reason, message);
        desk_refusal(&desk, &refusing, &error, &preview).await;
        return Err(error);
    }
    let mut caller = McpCaller::new(&ctx.writes, &ctx.policy.writes, Some(Via::Plan), fields);
    caller.sending = Some(sending);
    let before = desk.entries();
    let sent = desk
        .commit(client.low_level(), client.limits(), &caller, &preview)
        .await;
    ctx.writes
        .signals
        .ledger_settled(&before, &desk, caller.announced());
    outcome(preview.device, Via::Plan, &ctx.principal, sent)
}

async fn desk_refusal(desk: &Desk, caller: &McpCaller<'_>, error: &ToolError, preview: &Preview) {
    let mut fields = items(preview);
    fields["outcome"] = json!({ "result": "refused", "why": error.json() });
    desk.record(caller, "write", fields).await;
}

/// The workspace's desk, under its lock; refused when another front end
/// holds it (the TUI, say), or its ledger file can't be used (#2985), with
/// nothing sent.
pub(crate) async fn open<T: TransportPort + 'static>(
    ctx: &Ctx<T>,
    workspace: &Workspace,
    caller: &McpCaller<'_>,
) -> Result<Desk, ToolError> {
    let origin = Origin::mcp(ctx.principal.clone());
    let mut desk = Desk::open(Some(&workspace.dir), context(workspace), origin);
    if let Some(why) = desk.missing() {
        let error = match desk.ledger_error() {
            Some(error) => ToolError::ledger(error),
            None => ToolError::refused("workspace-locked", why.to_string()),
        };
        desk.record(
            caller,
            "write",
            json!({ "outcome": { "result": "refused", "why": error.json() } }),
        )
        .await;
        return Err(error);
    }
    let before = desk.entries();
    desk.settle_abandoned(caller).await;
    ctx.writes.signals.ledger_settled(&before, &desk, false);
    Ok(desk)
}

/// `result`, one write's or revert's, saying why the audit log doesn't hold
/// its outcome when recording it there failed (#2969).
pub(crate) fn with_audit(mut result: Value, unrecorded: Option<&str>) -> Value {
    if let Some(why) = unrecorded {
        result["audit"] = json!(why);
    }
    result
}

/// The result: each write's outcome and ledger entry, or the error body
/// when not every write was acknowledged; approved `via`, by `principal`
/// at the TUI.
pub(crate) fn outcome(
    device: u32,
    via: Via,
    principal: &str,
    sent: Vec<Sent>,
) -> Result<Value, ToolError> {
    if !sent.is_empty()
        && sent
            .iter()
            .all(|s| s.outcome == Outcome::NotSent(STALE.into()))
    {
        return Err(ToolError::refused("stale", STALE));
    }
    let results: Vec<Value> = sent
        .iter()
        .map(|s| {
            let result = json!({
                "target": s.label,
                "outcome": s.outcome.json(),
                "applied": s.outcome.applied(),
                "ledger_id": s.entry,
            });
            with_audit(result, s.audit.as_deref())
        })
        .collect();
    let ids: Vec<u64> = sent.iter().filter_map(|s| s.entry).collect();
    let mut body = json!({
        "device": device,
        "approval": { "confirmed_via": via.name(), "approved_by": via.by(principal) },
        "results": results,
    });
    if !ids.is_empty() {
        body["revert"] = json!(format!(
            "bacnet_revert with entries {ids:?} puts the pre-images back"
        ));
    }
    let error = if sent.iter().any(|s| s.outcome == Outcome::Timeout) {
        Some("timeout")
    } else if sent.iter().any(|s| s.outcome.applied().is_none()) {
        Some("failed")
    } else if sent
        .iter()
        .any(|s| matches!(s.outcome, Outcome::Refused(_) | Outcome::Denied))
    {
        Some("bacnet")
    } else if sent.iter().any(|s| s.outcome != Outcome::Ack) {
        Some("refused")
    } else {
        None
    };
    match error {
        None => Ok(body),
        Some(error) => {
            body["error"] = json!(error);
            if sent.iter().any(|s| s.outcome.applied().is_none()) {
                body["applied"] = json!("unknown");
            }
            Err(ToolError::Write(body))
        }
    }
}
