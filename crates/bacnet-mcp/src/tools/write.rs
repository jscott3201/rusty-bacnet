//! `bacnet_write` (#2068; design §7.4): property writes through the TUI's
//! preview tiers, ledger and audit log, approved by a plan grant or, for
//! T1 only, by the client's confirmation.
//!
//! The first call reads the targets and previews the change. A plan grant
//! that covers it sends it at once; otherwise the result is
//! `input_required`, with an elicitation form showing the canonical
//! targets and a sealed `requestState`. The retry brings the form's answer
//! and the state back: the state is opened (once, for this caller, within
//! 120 s), the targets are read again under the workspace's lock, a
//! preview that changed is refused as stale, and the writes go through
//! the shared desk, which records each in the ledger before it is sent.
//! A client older than 2026-07-28 that takes the older elicitation
//! requests is asked by the server instead (`write_confirm`, #2158), and
//! its answer goes through the same retry. Targets are numbers only:
//! nothing a device reports chooses what is written.

use std::sync::Arc;

use bacnet_ops::DeviceAddress;
use bacnet_ops::parse::{parse_object_specifier, parse_property, parse_value_for};
use bacnet_ops::target::AddressStyle;
use bacnet_tool::safety::audit::{Audit, Context};
use bacnet_tool::safety::desk::{self, Caller, Unplanned};
use bacnet_tool::safety::ledger::{Ledger, Origin};
use bacnet_tool::safety::{
    FrontEnd, Gate, Outcome, Preview, Tier, WriteSpec, item_json, text, tiers, write_json,
};
use bacnet_transport::port::TransportPort;
use bacnet_types::enums::{ObjectType, PropertyIdentifier};
use bacnet_types::primitives::ObjectIdentifier;
use rmcp::RoleServer;
use rmcp::model::{InputRequest, InputRequests, InputRequiredResult, InputResponses};
use serde::Deserialize;
use serde_json::{Map, Value, json};

use super::write_task::{self, Handoff, hand_off};
use super::{Spec, schema};
use crate::context::{Call, Ctx, DeviceArg};
use crate::errors::ToolError;
use crate::policy::{MAX_WRITES, Workspace};
use crate::writes::seal::State;
use crate::writes::{Approval, Approver, ClientElicitation, Deny, McpCaller, Via, preview_digest};

pub(crate) const NAME: &str = "bacnet_write";

/// The key of the confirmation form in `inputRequests`.
pub(crate) const CONFIRM: &str = "confirm";

/// The longest `reason`, in characters: what its schema says, and what is
/// refused past (#2969).
const MAX_REASON: usize = 200;

/// What the descriptions say of the strongest group (#2973): a person
/// sends it from the bacnet TUI, and no other way is named to an agent.
macro_rules! person_only_note {
    () => {
        "A Command object's present-value, a Program's program-change, a Network Port's \
         command and file-size of a File a BACnet/SC port keeps a certificate in are refused \
         (person-only): a person sends them from the bacnet TUI."
    };
}

/// `bacnet_write`'s description on a session attached to the TUI.
pub(super) fn attached() -> String {
    format!(
        "Write properties of one device's objects, through the preview tiers, ledger and audit \
         log of the bacnet TUI this agent is attached to. Targets are numeric (device instance, \
         type:instance objects); values are numbers, booleans, null (relinquish a commandable \
         slot) or the value grammar. The person at the TUI confirms each write in its preview \
         dialog, at any tier; the call waits for that answer (declined after {} s), and requests \
         queue one at a time. {} Each applied write is kept in the ledger with its pre-image \
         for bacnet_revert.",
        bacnet_tool::safety::PREVIEW_LIFETIME.as_secs(),
        person_only_note!(),
    )
}

pub(super) const SPEC: Spec = Spec {
    name: NAME,
    title: "Write BACnet properties",
    description: concat!(
        "Write properties of one device's objects, through the same preview tiers, ledger and \
         audit log as the bacnet TUI. Targets are numeric (device instance, type:instance \
         objects); values are numbers, booleans, null (relinquish a commandable slot) or the \
         bacnet value grammar. A T1 write (a plain value of an input, output or value object, \
         most names and other text, or units, at priority 9 to 16 or with none) asks the user \
         to confirm through the client. Any other write off that list is T3 here at any \
         priority. T2 and T3 writes are refused (needs-verified-approver) unless a plan grant \
         covers them; a plan never covers one whose tier comes from the object type, nor a \
         property whose value is a priority, an address, a place to write or report to, or \
         what an object writes at its own priority (a schedule's contents, say). ",
        person_only_note!(),
        " Each applied write is kept in the ledger with its pre-image for bacnet_revert."
    ),
    input,
    output,
    idempotent: false,
    open_world: true,
    passive: false,
};

fn input() -> Value {
    schema::input(
        json!({
            "device": schema::device(),
            "writes": {
                "type": "array",
                "minItems": 1,
                "maxItems": MAX_WRITES,
                "items": {
                    "type": "object",
                    "properties": {
                        "object": schema::object(),
                        "property": {
                            "type": "string",
                            "description": "kebab-case name or number, with [index] for one array \
                                            element; present-value when left out",
                        },
                        "value": {
                            "type": ["number", "boolean", "string", "object", "null"],
                            "description": "A number, a boolean, null to relinquish, a typed value \
                                            ({\"value\": 1}) or the value grammar (\"active\")",
                        },
                        "priority": { "type": "integer", "minimum": 1, "maximum": 16 },
                    },
                    "required": ["object", "value"],
                    "additionalProperties": false,
                },
            },
            "batch": {
                "type": "boolean",
                "description": "Send as one WritePropertyMultiple (a T2 change)",
            },
            "reason": { "type": "string", "maxLength": MAX_REASON },
        }),
        &["device", "writes"],
    )
}

fn output() -> Value {
    schema::output(json!({
        "device": { "type": "integer" },
        "approval": {
            "type": "object",
            "properties": {
                "confirmed_via": { "enum": ["elicitation", "server-elicitation", "plan", "tui"] },
                "approved_by": { "type": "string" },
            },
        },
        "results": {
            "type": "array",
            "items": {
                "type": "object",
                "properties": {
                    "target": { "type": "string" },
                    "outcome": { "type": "object" },
                    "applied": { "type": ["boolean", "null"] },
                    "ledger_id": { "type": ["integer", "null"] },
                    "audit": {
                        "type": "string",
                        "description": "Why the audit log doesn't hold this outcome; left out \
                                        when it does",
                    },
                },
                "required": ["target", "outcome", "applied", "ledger_id"],
            },
        },
        "applied": { "type": "string" },
        "sent": { "type": "boolean" },
        "ledger_ids": { "type": "array", "items": { "type": "integer" } },
        "ledger": { "type": "string" },
        "revert": { "type": "string" },
        "reason": { "type": "string" },
        "message": { "type": "string" },
    }))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Args {
    device: DeviceArg,
    writes: Vec<Item>,
    #[serde(default)]
    pub(super) batch: bool,
    pub(super) reason: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Item {
    object: String,
    property: Option<String>,
    value: Value,
    priority: Option<u8>,
}

/// What the client says about itself, from the request.
#[derive(Debug, Clone, Default)]
pub(crate) struct Peer {
    /// The name the client claims, cleaned and capped.
    pub(crate) name: Option<String>,
    /// It takes form elicitations over multi round-trip requests.
    pub(crate) form: bool,
    /// The session, when the client is older than 2026-07-28 and takes
    /// the older elicitation requests: the server asks it to confirm.
    pub(crate) session: Option<rmcp::service::Peer<RoleServer>>,
    /// The request's id, for the audit log.
    pub(crate) request_id: String,
}

/// The retry's part of a request: the sealed state and the form's answer.
#[derive(Debug, Default)]
pub(crate) struct Retry {
    pub(crate) state: Option<String>,
    pub(crate) responses: Option<InputResponses>,
    /// The answer came from an elicitation request the server sent, not
    /// from a retry the client made.
    pub(crate) server: bool,
}

/// A step of a write or revert: waiting for the client's confirmation
/// (until the sealed state's lifetime ends at the instant given), or
/// handed to a task of its own, which the call then waits for.
pub(crate) enum Step {
    Ask(InputRequiredResult, tokio::time::Instant),
    Sending(Handoff),
    /// An attached session's write, previewed at its tier over MCP, or its
    /// revert of these ledger entries, for the TUI to approve (#2185).
    Wait(Box<Preview>, Tier, Option<Box<super::revert::Reverting>>),
}

/// A value as the value grammar's text; `None` relinquishes.
fn value_text(value: &Value) -> Result<Option<String>, ToolError> {
    match value {
        Value::Null => Ok(None),
        Value::Bool(on) => Ok(Some(on.to_string())),
        Value::Number(n) => Ok(Some(n.to_string())),
        Value::String(text) => Ok(Some(text.clone())),
        Value::Object(map) => match map.get("value") {
            Some(inner @ (Value::Number(_) | Value::Bool(_) | Value::String(_))) => {
                value_text(inner)
            }
            _ => Err(ToolError::invalid(
                "value",
                "a typed value needs a \"value\"",
            )),
        },
        Value::Array(_) => Err(ToolError::invalid("value", "one value a write")),
    }
}

/// One write the call asks for, checked before the device is looked up.
struct Checked {
    object: ObjectIdentifier,
    property: PropertyIdentifier,
    index: Option<u32>,
    value: Option<String>,
    priority: Option<u8>,
}

impl Checked {
    /// The write, to `device` at `address`, the address the call's handle
    /// is pinned to (#2560).
    fn at(self, address: &DeviceAddress, device: u32) -> WriteSpec {
        WriteSpec {
            address: address.clone(),
            device,
            object: self.object,
            property: self.property,
            index: self.index,
            value: self.value,
            priority: self.priority,
        }
    }
}

/// The writes `args` asks for, checked before anything is looked up, read
/// or sent, or a person asked: a reason that fits, numeric targets, values
/// in the grammar, and neither a Priority_Array element nor the strongest
/// group (#2973), which the server never sends.
fn checked(args: &Args) -> Result<Vec<Checked>, ToolError> {
    if args.writes.is_empty() || args.writes.len() > MAX_WRITES {
        return Err(ToolError::invalid(
            "writes",
            format!("1 to {MAX_WRITES} writes a call"),
        ));
    }
    if args.writes.len() > 1 && !args.batch {
        return Err(ToolError::invalid(
            "writes",
            "several writes go as one batch: set batch",
        ));
    }
    // Refused rather than cut, so the log never holds half a reason.
    let length = args.reason.as_ref().map_or(0, |r| r.chars().count());
    if length > MAX_REASON {
        return Err(ToolError::invalid(
            "reason",
            format!("at most {MAX_REASON} characters, and this one has {length}"),
        ));
    }
    args.writes
        .iter()
        .map(|item| {
            let (object_type, instance) = parse_object_specifier(&item.object)
                .map_err(|e| ToolError::invalid("object", e))?;
            let object = ObjectIdentifier::new(object_type, instance)
                .map_err(|e| ToolError::invalid("object", e.to_string()))?;
            let (property, index) = match &item.property {
                Some(text) => {
                    parse_property(text).map_err(|e| ToolError::invalid("property", e))?
                }
                None => (PropertyIdentifier::PRESENT_VALUE, None),
            };
            if property == PropertyIdentifier::PRIORITY_ARRAY {
                return Err(ToolError::refused(
                    "read-only-property",
                    "Priority_Array is read-only: command or relinquish a slot by writing \
                     present-value with that priority (null relinquishes)",
                ));
            }
            if let Some(why) = tiers::reach(object_type, property).person_only() {
                return Err(person_only(object, property, why));
            }
            let value = value_text(&item.value)?;
            if let Some(text) = &value {
                parse_value_for(object_type, property, index, text)
                    .map_err(|e| ToolError::invalid("value", e))?;
            }
            Ok(Checked {
                object,
                property,
                index,
                value,
                priority: item.priority,
            })
        })
        .collect()
}

/// The refusal of a write to the strongest group (#2973): an agent never
/// sends it, whatever approves it; a person may, at T3.
fn person_only(object: ObjectIdentifier, property: PropertyIdentifier, why: &str) -> ToolError {
    let target = format!(
        "{} {}",
        bacnet_ops::label::object_label(object),
        bacnet_ops::label::kebab(property),
    );
    ToolError::refused("person-only", person_only_text(&target, why))
}

/// The refusal of a write `preview` holds for a person only (#3117): one
/// to a File its device's BACnet/SC ports name, or to any File when they
/// couldn't be learned, refused as the strongest group is before anything
/// is read ([`checked`]), whatever would approve it.
pub(super) fn for_a_person(preview: &Preview) -> Option<ToolError> {
    let (item, why) = preview.person_only()?;
    Some(person_only(item.spec.object, item.spec.property, why))
}

/// What an agent is told of a write to the strongest group at `target`:
/// that a person sends it from the bacnet TUI, and no other way (#2973).
pub(super) fn person_only_text(target: &str, why: &str) -> String {
    format!(
        "{target} is not sent over MCP: {why}. A person sends it from the bacnet TUI, at T3; nothing was sent"
    )
}

/// The audit log's context for this server's workspace.
pub(crate) fn context(workspace: &Workspace) -> Context {
    Context {
        profile: workspace.profile.clone(),
        transport: workspace.transport,
        local: workspace.local.clone(),
    }
}

/// The fields every record of this call carries.
pub(crate) fn fields(principal: &str, peer: &Peer, raw: &Map<String, Value>) -> Map<String, Value> {
    let mut fields = Map::new();
    fields.insert("tool".into(), json!(NAME));
    fields.insert("principal".into(), json!(principal));
    fields.insert("client".into(), json!({ "claimed_name": peer.name }));
    fields.insert("args_digest".into(), json!(crate::cursor::digest(raw)));
    fields.insert("request_id".into(), json!(peer.request_id));
    fields
}

/// Record a refusal (nothing sent) without the workspace's lock: the
/// audit log is append-only, and another front end may hold the ledger.
pub(crate) async fn audit_refusal(
    workspace: &Workspace,
    caller: &McpCaller<'_>,
    event: &str,
    why: &ToolError,
    mut fields: Value,
) {
    let audit = match Audit::open(&workspace.dir, context(workspace)) {
        Ok(audit) => audit.written_by(FrontEnd::Mcp, None),
        Err(error) => return tracing::error!("{error}"),
    };
    if let Value::Object(map) = &mut fields {
        map.insert(
            "outcome".into(),
            json!({ "result": "refused", "why": why.json() }),
        );
        for (key, value) in caller.fields() {
            map.entry(key).or_insert(value);
        }
    }
    if let Err(error) = audit.record(caller.level(), event, fields).await {
        tracing::error!("{error}");
    }
}

/// Record each write of `preview` as not sent, and why, without the
/// workspace's lock: the records
/// [`Desk::not_sent`](bacnet_tool::safety::desk::Desk::not_sent) makes.
async fn audit_unsent(workspace: &Workspace, caller: &McpCaller<'_>, preview: &Preview, why: &str) {
    let audit = match Audit::open(&workspace.dir, context(workspace)) {
        Ok(audit) => audit.written_by(FrontEnd::Mcp, None),
        Err(error) => return tracing::error!("{error}"),
    };
    let outcome = Outcome::NotSent(why.into());
    for item in &preview.items {
        let mut fields = write_json(preview, item, Some(&outcome));
        if let Value::Object(map) = &mut fields {
            for (key, value) in caller.fields() {
                map.entry(key).or_insert(value);
            }
        }
        if let Err(error) = audit.record(caller.level(), "write", fields).await {
            tracing::error!("{error}");
        }
    }
}

/// The refusal of writes the ledger couldn't record as planned (#3332).
pub(super) fn unrecordable(why: &str) -> ToolError {
    ToolError::refused("unrecordable", format!("{why}; nothing was sent"))
}

/// Give `preview` the tier it takes over MCP ([`over_mcp`]), when it isn't
/// blocked, so its records name that one.
pub(super) fn raise(preview: &mut Preview) {
    if let Gate::Allowed(tier) = preview.gate {
        over_mcp(preview, tier);
    }
}

pub(super) fn items(preview: &Preview) -> Value {
    json!({
        "items": preview.items.iter().map(item_json).collect::<Vec<_>>(),
        "tier": preview.gate.name(),
    })
}

/// Run one `bacnet_write` call: the first, or the retry with the client's
/// confirmation.
pub(crate) async fn run<T: TransportPort + 'static>(
    ctx: &Arc<Ctx<T>>,
    call: &Call,
    raw: &Map<String, Value>,
    retry: Retry,
    peer: &Peer,
) -> Result<Step, ToolError> {
    let args: Args = serde_json::from_value(Value::Object(raw.clone()))
        .map_err(|e| ToolError::invalid("writes", e.to_string()))?;
    let workspace =
        ctx.policy.writes.workspace.clone().ok_or_else(|| {
            ToolError::refused("write-not-granted", "no workspace for the ledger")
        })?;
    let fields = fields(&ctx.principal, peer, raw);
    let refusing = McpCaller::new(&ctx.writes, &ctx.policy.writes, None, fields.clone());
    let checked = match checked(&args) {
        Ok(checked) => checked,
        Err(error @ ToolError::Refused { .. }) => {
            // A policy refusal (Priority_Array, the strongest group),
            // recorded like the others, before the device is looked up.
            audit_refusal(&workspace, &refusing, "write", &error, json!({})).await;
            return Err(error);
        }
        Err(error) => return Err(error),
    };
    let device = ctx.device(call, &args.device).await?;
    let address = device.handle.address();
    let specs: Vec<WriteSpec> = checked
        .into_iter()
        .map(|write| write.at(&address, device.instance))
        .collect();
    let account = Arc::clone(&call.account);
    match retry.state {
        None if ctx.writes.plan(&ctx.policy.writes).is_some() => {
            let sending = write_task::sending();
            let work = write_task::planned(
                Arc::clone(ctx),
                workspace.clone(),
                specs,
                args,
                fields.clone(),
                Arc::clone(&sending),
            );
            Ok(Step::Sending(hand_off(
                ctx, workspace, account, sending, fields, work,
            )))
        }
        None => preview(ctx, &workspace, &refusing, &specs, &args, raw, peer).await,
        Some(_) => {
            let (state, via) = redeem(ctx, (NAME, "write"), &refusing, raw, retry).await?;
            let sending = write_task::sending();
            let work = write_task::confirmed(
                Arc::clone(ctx),
                workspace.clone(),
                (specs, args),
                (state, via),
                fields.clone(),
                Arc::clone(&sending),
            );
            Ok(Step::Sending(hand_off(
                ctx, workspace, account, sending, fields, work,
            )))
        }
    }
}

/// The confirmation a retry of `tool` brings (audited as `event` when
/// refused): the sealed state, opened once for this caller and tool and
/// these arguments, and the form's answer, a yes; with how it was asked.
/// Anything else is refused and audited, with nothing sent.
pub(crate) async fn redeem<T: TransportPort + 'static>(
    ctx: &Ctx<T>,
    (tool, event): (&str, &str),
    refusing: &McpCaller<'_>,
    raw: &Map<String, Value>,
    retry: Retry,
) -> Result<(State, Via), ToolError> {
    let workspace =
        ctx.policy.writes.workspace.as_ref().ok_or_else(|| {
            ToolError::refused("write-not-granted", "no workspace for the ledger")
        })?;
    let token = retry.state.unwrap_or_default();
    let opened = match ctx.writes.sealer.open(&token, &ctx.principal, tool) {
        Ok(state) if state.args == crate::cursor::digest(raw) => Ok(state),
        Ok(_) => Err(ToolError::refused(
            "confirmation-mismatch",
            "the retry's arguments differ from the ones confirmed; nothing was sent",
        )),
        Err(why) => Err(ToolError::refused(
            why.reason(),
            "the confirmation state isn't one this server issued to this caller and tool, has \
             expired, or was used before; nothing was sent",
        )),
    };
    let state = match opened {
        Ok(state) => state,
        Err(error) => {
            audit_refusal(workspace, refusing, event, &error, json!({})).await;
            return Err(error);
        }
    };
    let via = if retry.server {
        Via::ServerElicitation
    } else {
        Via::Elicitation
    };
    if let Some(why) = declined(retry.responses.as_ref()) {
        let error = ToolError::refused("declined", format!("the user {why}"));
        let fields = json!({ "why": why, "asked_via": via.name() });
        audit_refusal(workspace, refusing, "declined", &error, fields).await;
        return Err(error);
    }
    Ok((state, via))
}

/// The refusal of a write the server asked, or would have asked, an
/// older client to confirm (#2158) with no answer to go on: none in time,
/// the call cancelled, the session ending (`confirmation-expired`), or
/// another confirmation waiting (`confirmation-pending`), with `why`.
/// Audited; nothing was sent. The sealed state was never handed out, so
/// nothing can redeem it.
pub(crate) async fn unconfirmed<T: TransportPort + 'static>(
    ctx: &Ctx<T>,
    (tool, raw): (&str, &Map<String, Value>),
    peer: &Peer,
    (reason, why): (&'static str, &str),
) -> ToolError {
    let error = ToolError::refused(
        reason,
        format!("the write wasn't confirmed: {why}; nothing was sent"),
    );
    if let Some(workspace) = &ctx.policy.writes.workspace {
        let mut fields = fields(&ctx.principal, peer, raw);
        fields.insert("tool".into(), json!(tool));
        let caller = McpCaller::new(&ctx.writes, &ctx.policy.writes, None, fields);
        // Nothing was asked for a write refused as pending.
        let fields = if reason == "confirmation-pending" {
            json!({ "why": why })
        } else {
            json!({ "why": why, "asked_via": Via::ServerElicitation.name() })
        };
        let event = if tool == NAME { "write" } else { "revert" };
        audit_refusal(workspace, &caller, event, &error, fields).await;
    }
    error
}

/// Why the form's answer isn't a confirmation, if it isn't.
fn declined(responses: Option<&InputResponses>) -> Option<&'static str> {
    let Some(answer) = responses.and_then(|r| r.get(CONFIRM)) else {
        return Some("gave no answer");
    };
    match answer["action"].as_str() {
        Some("accept") if answer["content"]["confirm"] == json!(true) => None,
        Some("accept") => Some("did not tick confirm"),
        Some("decline") => Some("declined"),
        _ => Some("cancelled"),
    }
}

/// The refusal for a blocked change.
pub(super) fn blocked(preview: &Preview, why: &str) -> ToolError {
    let six = preview.items.iter().any(|item| item.priority == Some(6));
    let reason = if six { "priority-6" } else { "blocked" };
    ToolError::refused(reason, why.to_string())
}

/// The first call without a plan grant: preview, then ask, or refuse.
async fn preview<T: TransportPort + 'static>(
    ctx: &Arc<Ctx<T>>,
    workspace: &Workspace,
    caller: &McpCaller<'_>,
    specs: &[WriteSpec],
    args: &Args,
    raw: &Map<String, Value>,
    peer: &Peer,
) -> Result<Step, ToolError> {
    let client = ctx.client()?;
    // Without the workspace's lock: the ledger file says which slots are
    // this principal's (another writer's are another commander's, #2988),
    // and the retry reads everything again under the lock. A file that
    // can't be used refuses the write before anything is read or asked
    // (#2985): no write could be recorded in it.
    let ledger = match Ledger::open(&workspace.dir) {
        Ok(ledger) => Some(ledger),
        Err(error) => {
            let error = ToolError::ledger(&error);
            audit_refusal(workspace, caller, "write", &error, json!({})).await;
            return Err(error);
        }
    };
    let writer = Origin::mcp(ctx.principal.clone());
    let prepared = desk::prepare(
        client.low_level(),
        client.limits(),
        caller,
        specs,
        args.batch,
        false,
        ledger.as_ref().map(|ledger| (ledger, &writer)),
    )
    .await;
    let mut preview = match prepared {
        Ok(preview) => preview,
        Err(Unplanned::Unrecordable { mut preview, why }) => {
            raise(&mut preview);
            audit_unsent(workspace, caller, &preview, &why).await;
            return Err(unrecordable(&why));
        }
        Err(unplanned) => return Err(ToolError::Failed(unplanned.into())),
    };
    // Before the TUI or a client is asked: neither may approve it.
    if let Some(error) = for_a_person(&preview) {
        audit_refusal(workspace, caller, "write", &error, items(&preview)).await;
        return Err(error);
    }
    let tier = match preview.gate.clone() {
        // Raised before the approver and the audit see it; an ask is only
        // ever made at T1, which this leaves as planned, so the sealed
        // digest is the planner's, as the retry computes it.
        Gate::Allowed(tier) => over_mcp(&mut preview, tier),
        Gate::Blocked(why) => {
            let error = blocked(&preview, &why);
            audit_refusal(workspace, caller, "write", &error, items(&preview)).await;
            return Err(error);
        }
    };
    if ctx.attached.is_some() {
        return Ok(Step::Wait(Box::new(preview), tier, None));
    }
    let approver: Box<dyn Approver> = if ctx.policy.writes.offered() {
        Box::new(ClientElicitation {
            arm: ctx.policy.writes.arm,
            armed: ctx.writes.is_armed(),
            supported: peer.form || peer.session.is_some(),
        })
    } else {
        Box::new(Deny)
    };
    match approver.approve(&ctx.principal, &preview, tier) {
        Approval::Ask { arm } => {
            let good_until = ctx.writes.sealer.good_until();
            let state = ctx.writes.sealer.seal(
                &ctx.principal,
                NAME,
                crate::cursor::digest(raw),
                preview_digest(&preview),
                arm,
            );
            let style = client.address_style();
            Ok(Step::Ask(
                ask(&preview, tier, (arm, style), state),
                good_until,
            ))
        }
        Approval::Refused { reason, message } => {
            let error = ToolError::refused(reason, message);
            audit_refusal(workspace, caller, "write", &error, items(&preview)).await;
            Err(error)
        }
        Approval::Approved(_) => unreachable!("a client's confirmation is asked for"),
    }
}

/// Raise `preview`, planned at `tier`, to the tier it takes over MCP, and
/// return that tier (#2973): the planner's, except that a write off the
/// allow-list is T3 at any priority (Out_Of_Service, an Accumulator's
/// Present_Value at 16, an alarm limit), so a client's confirmation can't
/// approve it. The preview's tier and reason, the table's for the first
/// write it raises, say so, for the audit log and the TUI.
pub(super) fn over_mcp(preview: &mut Preview, tier: Tier) -> Tier {
    if tier == Tier::T3 {
        return tier;
    }
    let raised = preview
        .items
        .iter()
        .find_map(|item| raised(item.spec.object.object_type(), item.spec.property));
    let Some(why) = raised else {
        return tier;
    };
    preview.gate = Gate::Allowed(Tier::T3);
    preview.why = Some(why);
    Tier::T3
}

/// Why a write to `property` of an object of `object_type` is T3 over MCP
/// whatever its planned tier, when it is: it is off the allow-list (#2973).
pub(super) fn raised(
    object_type: ObjectType,
    property: PropertyIdentifier,
) -> Option<&'static str> {
    let reach = tiers::reach(object_type, property);
    let off_list = reach.tier() > Tier::T1;
    // `commanding()` never decides: the planner makes the group T3 first.
    if off_list || reach.commanding() {
        reach.why()
    } else {
        None
    }
}

/// The `input_required` result: the confirmation form and the state. The
/// address is written as the link writes it (`style`: an SC VMAC as hex).
fn ask(
    preview: &Preview,
    tier: Tier,
    (arm, style): (Option<u32>, AddressStyle),
    state: String,
) -> InputRequiredResult {
    form(message(preview, tier, style), arm, state)
}

/// What the confirmation of `preview` at `tier` says: the shared text
/// ([`text::confirmation`], which the one-shot CLI shows too), each value
/// cleaned and cut to 80 characters as device text is over MCP.
pub(super) fn message(preview: &Preview, tier: Tier, style: AddressStyle) -> String {
    text::confirmation(preview, tier, style, |text| {
        crate::untrusted::clean(text, 80).0
    })
}

/// The `input_required` result of a write or revert (#2968): the form
/// asking to confirm what `message` says, arming a session for `arm`
/// minutes too if set, and the sealed `state`.
pub(super) fn form(mut message: String, arm: Option<u32>, state: String) -> InputRequiredResult {
    let properties = json!({
        "confirm": { "type": "boolean", "title": "Send this write", "default": false },
    });
    if let Some(minutes) = arm {
        message.push_str(&format!(
            "\nConfirming also arms a write session for {minutes} minutes."
        ));
    }
    let request: InputRequest = serde_json::from_value(json!({
        "method": "elicitation/create",
        "params": {
            "mode": "form",
            "message": message,
            "requestedSchema": {
                "type": "object",
                "properties": properties,
                "required": ["confirm"],
            },
        },
    }))
    .expect("a well-formed elicitation");
    let mut requests = InputRequests::new();
    requests.insert(CONFIRM.into(), request);
    InputRequiredResult::new(Some(requests), Some(state))
}
