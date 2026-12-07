//! A one-shot `write` or `writem` on the shared write desk (#2979), as the
//! TUI and the MCP server write: the profile's workspace is locked and its
//! ledger opened before anything is sent, the device's instance read first
//! when the target gave only an address, the writes read and planned, the
//! change confirmed by its tier ([`guard::confirm_tier`]), then sent through
//! the ledger and the audit log as the one-shot CLI's writer, the OS user
//! ([`Origin::cli`]). The TUI on the profile lists and reverts them.

use std::sync::atomic::AtomicBool;

use bacnet_client::client::BACnetClient;
use bacnet_ops::DeviceAddress;
use bacnet_ops::limits::RequestLimits;
use bacnet_ops::raw::{Halt, Reader};
use bacnet_ops::target::AddressStyle;
use bacnet_tool::class::Class;
use bacnet_tool::safety::audit::Context;
use bacnet_tool::safety::desk::{Caller, Desk, STALE, Sent};
use bacnet_tool::safety::ledger::Origin;
use bacnet_tool::safety::{Gate, Level, Outcome, Preview, Tier, WriteSpec, item_json, text};
use bacnet_transport::port::TransportPort;
use bacnet_types::enums::PropertyIdentifier;
use bacnet_types::primitives::ObjectIdentifier;
use serde_json::{Map, Value, json};

use super::profile::Workspace;
use crate::core::guard::{self, Confirm, Policy, Reason, Refusal};
use crate::destination::Destination;

/// One write as asked: its target, its value as typed without the `@P`,
/// and its priority.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Asked {
    /// The object.
    pub(crate) object: ObjectIdentifier,
    /// The property.
    pub(crate) property: PropertyIdentifier,
    /// Array index, if any.
    pub(crate) index: Option<u32>,
    /// The value's text, which the planner reads.
    pub(crate) value: String,
    /// The priority asked for.
    pub(crate) priority: Option<u8>,
}

/// A `write` (one property) or a `writem` (a batch), and what its command
/// line allows.
#[derive(Debug, Clone)]
pub(crate) struct Request {
    /// `write` or `writem`.
    pub(crate) command: &'static str,
    /// The writes, in order.
    pub(crate) writes: Vec<Asked>,
    /// Sent as one WritePropertyMultiple.
    pub(crate) batch: bool,
    /// `--allow-write`, `--yes` and `--accept-tier`.
    pub(crate) policy: Policy,
}

/// What a write or a batch came to: its device, its tier, and each
/// write's outcome and ledger entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Done {
    /// The device's instance.
    pub(crate) device: u32,
    /// The change's tier.
    pub(crate) tier: Tier,
    /// Each write's result.
    pub(crate) sent: Vec<Sent>,
}

/// The one-shot command as the desk's caller: armed for this one command,
/// with dangerous operations as its profile allows. It never goes away
/// mid-write, and it reverts nothing, so it never looks for a device.
struct OneShot {
    /// `write` or `writem`, on each of its audit records.
    command: &'static str,
    /// The profile's `dangerous`.
    dangerous: bool,
}

impl Caller for OneShot {
    fn level(&self) -> Level {
        Level::Armed {
            dangerous: self.dangerous,
        }
    }

    fn refusal(&self) -> Option<String> {
        None
    }

    fn fields(&self) -> Map<String, Value> {
        let mut fields = Map::new();
        fields.insert("command".into(), json!(self.command));
        fields
    }

    fn may_look(&self) -> bool {
        false
    }
}

/// A value cleaned for the terminal and cut to 80 characters, as the
/// TUI's confirmation shows it.
fn shown(text: &str) -> String {
    let clean = crate::output::screen(text);
    match clean.char_indices().nth(80) {
        Some((cut, _)) => format!("{}…", &clean[..cut]),
        None => clean,
    }
}

/// Plan `request`'s writes to `to`, confirm them by their tier through
/// `confirm`, and send them on `workspace`'s desk. A refusal, with nothing
/// sent and the refusal audited, comes back as a boxed [`Refusal`].
pub(crate) async fn send<T: TransportPort + 'static>(
    client: &BACnetClient<T>,
    workspace: &Workspace,
    to: &Destination,
    request: Request,
    confirm: &mut dyn Confirm,
) -> Result<Done, Box<dyn std::error::Error>> {
    let Request {
        command,
        writes,
        batch,
        policy,
    } = request;
    let caller = OneShot {
        command,
        dangerous: workspace.dangerous,
    };
    let mut desk = open(workspace, &caller).await?;
    desk.settle_abandoned(&caller).await;
    let rate = RequestLimits::new(0);
    let style = AddressStyle::of(client.transport());
    let device = match to.instance {
        Some(instance) => instance,
        None => instance(client, &rate, &to.address, style).await?,
    };
    let specs: Vec<WriteSpec> = writes
        .into_iter()
        .map(|asked| WriteSpec {
            address: to.address.clone(),
            device,
            object: asked.object,
            property: asked.property,
            index: asked.index,
            value: Some(asked.value),
            priority: asked.priority,
        })
        .collect();
    let preview = desk
        .prepare(client, &rate, &caller, &specs, batch, workspace.dangerous)
        .await
        .map_err(|why| format!("{why}; nothing was sent"))?;
    let refusal = desk.write_refusal(&caller, &preview, workspace.dangerous);
    let (Gate::Allowed(tier), None) = (&preview.gate, &refusal) else {
        let why = refusal.unwrap_or_else(|| preview.gate.name());
        let message = format!("{command} was refused: {why}; nothing was sent");
        let refusal = Refusal::because(
            Reason::Blocked,
            command,
            Some(Class::Write),
            vec![],
            message,
        );
        return Err(refused(&desk, &caller, &preview, refusal).await);
    };
    let tier = *tier;
    let text = || text::confirmation(&preview, tier, style, shown);
    let checked = guard::confirm_tier(command, (tier, preview.why), device, policy, confirm, text);
    let asked = match checked {
        Ok(asked) => asked,
        Err(refusal) => return Err(refused(&desk, &caller, &preview, refusal).await),
    };
    // A change confirmed here is read again before it goes, as the TUI's
    // is; one not asked about was read just now.
    let sent = if asked {
        let dangerous = workspace.dangerous;
        desk.execute(client, &rate, &caller, &preview, dangerous)
            .await
    } else {
        desk.commit(client, &rate, &caller, &preview).await
    };
    let stale = Outcome::NotSent(STALE.into());
    if !sent.is_empty() && sent.iter().all(|s| s.outcome == stale) {
        return Err(format!("{command}: {STALE}; nothing was sent").into());
    }
    Ok(Done {
        device: preview.device,
        tier,
        sent,
    })
}

/// `workspace`'s desk, under its lock, written as the OS user's one-shot
/// CLI. Refused, and the refusal audited, when another front end holds
/// the workspace (a TUI or an MCP server on the profile), or the ledger
/// file can't be used (#2985).
async fn open(workspace: &Workspace, caller: &OneShot) -> Result<Desk, Box<dyn std::error::Error>> {
    let context = Context {
        profile: Some(workspace.name.clone()),
        transport: workspace.transport,
        local: workspace.local.clone(),
    };
    let origin = Origin::cli(crate::core::writer::principal());
    let desk = Desk::open(Some(&workspace.dir), context, origin);
    let Some(why) = desk.missing() else {
        return Ok(desk);
    };
    let (command, name) = (caller.command, &workspace.name);
    let (reason, why) = match desk.ledger_error() {
        Some(error) => (
            Reason::LedgerUnusable,
            format!("the ledger of profile {name} can't be used: {error}"),
        ),
        None => (
            Reason::WorkspaceLocked,
            format!("the workspace of profile {name} can't be used: {why}"),
        ),
    };
    let message = format!("{command}: {why}; nothing was sent");
    let refusal = Refusal::because(reason, command, Some(Class::Write), vec![], message);
    let outcome = json!({ "result": "refused", "why": refusal.json() });
    desk.record(caller, "write", json!({ "outcome": outcome }))
        .await;
    Err(Box::new(refusal))
}

/// Record `refusal` of `preview` in the audit log: declined when the
/// person at the terminal didn't confirm it, else refused. Then return it.
async fn refused(
    desk: &Desk,
    caller: &OneShot,
    preview: &Preview,
    refusal: Refusal,
) -> Box<dyn std::error::Error> {
    let items: Vec<Value> = preview.items.iter().map(item_json).collect();
    let tier = preview.gate.name();
    if refusal.reason == Reason::NotConfirmed {
        let fields = json!({ "items": items, "tier": tier, "why": "not confirmed" });
        desk.record(caller, "declined", fields).await;
    } else {
        let outcome = json!({ "result": "refused", "why": refusal.json() });
        let fields = json!({ "items": items, "tier": tier, "outcome": outcome });
        desk.record(caller, "write", fields).await;
    }
    Box::new(refusal)
}

/// The instance of the device at `address`: its Device object's identifier,
/// read by the wildcard instance, which a device answers as its own.
async fn instance<T: TransportPort + 'static>(
    client: &BACnetClient<T>,
    rate: &RequestLimits,
    address: &DeviceAddress,
    style: AddressStyle,
) -> Result<u32, String> {
    let cancel = AtomicBool::new(false);
    let mut reader = Reader {
        client,
        device: address.clone(),
        instance: None,
        rate,
        cancel: &cancel,
        rpm: true,
    };
    reader.instance().await.map_err(|halt| {
        let why = match halt {
            Halt::Device(error) => error.to_string(),
            Halt::Cancelled => "cancelled".into(),
        };
        format!(
            "reading which device answers at {}: {why}; nothing was written",
            address.styled(style)
        )
    })
}
