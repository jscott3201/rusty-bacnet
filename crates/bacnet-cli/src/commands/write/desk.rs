//! A one-shot `write` or `writem` on the shared write desk (#2979), as the
//! TUI and the MCP server write: the profile's workspace is locked and its
//! ledger opened before any transport is built ([`open`]), the device's
//! instance read first when the target gave only an address, the writes
//! read and planned, the change confirmed by its tier
//! ([`guard::confirm_tier`]; a write for a person only at a terminal
//! alone), then sent through the ledger and the audit log as the one-shot
//! CLI's writer, the OS user ([`Origin::cli`]). The TUI on the profile
//! lists and reverts them.

use std::sync::atomic::AtomicBool;

use bacnet_client::client::BACnetClient;
use bacnet_ops::DeviceAddress;
use bacnet_ops::label::{kebab, object_label};
use bacnet_ops::limits::RequestLimits;
use bacnet_ops::raw::{Halt, Reader};
use bacnet_ops::target::AddressStyle;
use bacnet_tool::class::Class;
use bacnet_tool::safety::audit::Context;
use bacnet_tool::safety::certs::CertFiles;
use bacnet_tool::safety::desk::{Caller, Desk, STALE, Sent, Unplanned};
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
pub(super) struct OneShot {
    /// `write`, `writem` or `sc-cert`, on each of its audit records.
    pub(super) command: &'static str,
    /// The profile's `dangerous`.
    pub(super) dangerous: bool,
    /// A person at a terminal answers its confirmations: a write for a
    /// person only may go, once typed for (#2973, #3117).
    pub(super) person: bool,
    /// Which Files the device's BACnet/SC ports name, read once for the
    /// command's writes (#3117). Boxed: the `sc-cert` step, which never
    /// reads them through the desk, holds its caller across its requests,
    /// and its future has a bound (`future_size_tests`).
    pub(super) certs: Box<CertFiles>,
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

    fn person(&self) -> bool {
        self.person
    }

    fn cert_files(&self) -> Option<&CertFiles> {
        Some(&self.certs)
    }
}

/// The columns a confirmation's value lines keep to: a terminal this wide
/// or wider never wraps one, so no part of a value starts a line (#3002).
const COLUMNS: usize = 80;

/// A value cleaned for the terminal, as the TUI's confirmation shows it,
/// and cut to the columns left after its label's.
fn shown(text: &str, label: usize) -> String {
    let clean = crate::output::screen(text);
    crate::tui::ellipsize(&clean, COLUMNS.saturating_sub(label))
}

/// Plan `request`'s writes to `to`, confirm them by their tier through
/// `confirm`, and send them on `desk`, the profile's, which [`open`] took
/// before any transport was built. A refusal, with no write sent and the
/// refusal audited, comes back as a boxed [`Refusal`]; a read that failed
/// is audited as not sent and comes back as an error.
pub(crate) async fn send<T: TransportPort + 'static>(
    client: &BACnetClient<T>,
    workspace: &Workspace,
    desk: &mut Desk,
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
        person: confirm.interactive(),
        certs: Box::default(),
    };
    desk.settle_abandoned(&caller).await;
    let rate = RequestLimits::new(0);
    let style = AddressStyle::of(client.transport());
    let device = match to.instance {
        Some(instance) => instance,
        None => match instance(client, &rate, &to.address, style).await {
            Ok(instance) => instance,
            Err(why) => return Err(unread(desk, &caller, json!({}), why).await),
        },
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
        .await;
    let preview = match preview {
        Ok(preview) => preview,
        Err(Unplanned::Unread(why)) => {
            let fields = json!({ "device": device });
            return Err(unread(desk, &caller, fields, format!("{why}; nothing was written")).await);
        }
        Err(Unplanned::Refused(why)) => {
            let message = format!("{command} was refused: {why}; nothing was sent");
            let mut refusal = blocked(command, message);
            let outcome = json!({ "result": "refused", "why": refusal.json() });
            let fields = json!({ "device": device, "outcome": outcome });
            refusal.audit = desk.try_record(&caller, "write", fields).await.err();
            return Err(Box::new(refusal));
        }
        Err(Unplanned::Unrecordable { preview, why }) => {
            let message = format!("{command} was refused: {why}; nothing was sent");
            let mut refusal = blocked(command, message);
            let unsent = desk.not_sent(&caller, &preview, &why).await;
            refusal.audit = unsent.into_iter().find_map(|write| write.audit);
            return Err(Box::new(refusal));
        }
    };
    let refusal = desk.write_refusal(&caller, &preview, workspace.dangerous);
    let (Gate::Allowed(tier), None) = (&preview.gate, &refusal) else {
        let why = refusal.unwrap_or_else(|| preview.gate.name());
        let refusal = blocked(
            command,
            format!("{command} was refused: {why}; nothing was sent"),
        );
        return Err(refused(desk, &caller, &preview, refusal).await);
    };
    let tier = *tier;
    // A write for a person only goes after the typed T3 confirmation
    // alone, never on --accept-tier (maintainer decision, 2026-12-07).
    let policy = match person_only(&preview) {
        None => policy,
        Some(_) if confirm.interactive() => Policy {
            accept: None,
            ..policy
        },
        Some(why) => {
            let refusal = for_a_person(command, why);
            return Err(refused(desk, &caller, &preview, refusal).await);
        }
    };
    let text = || text::confirmation(&preview, tier, style, shown);
    let checked = guard::confirm_tier(command, (tier, preview.why), device, policy, confirm, text);
    let asked = match checked {
        Ok(asked) => asked,
        Err(refusal) => return Err(refused(desk, &caller, &preview, refusal).await),
    };
    // A change confirmed here is read again before it goes, as the TUI's
    // is (and recorded as declined, stale, when it changed); one not asked
    // about was read just now.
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

/// The first write of `preview` that is for a person only, as its target
/// and why: one a person sends only at a terminal, typing the device
/// instance (#2973), as the table's strongest group or a File the device's
/// BACnet/SC ports name (#3117).
fn person_only(preview: &Preview) -> Option<String> {
    let (item, why) = preview.person_only()?;
    let spec = &item.spec;
    let target = format!("{} {}", object_label(spec.object), kebab(spec.property));
    Some(format!("{target} is for a person only: {why}"))
}

/// The refusal of a write for a person only with stdin not a terminal.
pub(super) fn for_a_person(command: &'static str, why: String) -> Refusal {
    let message = format!(
        "{command}: {why}. Run it at a terminal, where it goes once the device instance is \
         typed; --accept-tier doesn't cover it; nothing was sent"
    );
    let mut refusal = Refusal::because(
        Reason::PersonOnly,
        command,
        Some(Class::Write),
        vec![],
        message,
    );
    refusal.tier = Some(Tier::T3);
    refusal
}

/// A write the planner refused or blocked.
pub(super) fn blocked(command: &'static str, message: String) -> Refusal {
    Refusal::because(
        Reason::Blocked,
        command,
        Some(Class::Write),
        vec![],
        message,
    )
}

/// Record a write that couldn't be planned because a read failed as not
/// sent, with `fields`, and return `why` as the error.
async fn unread(
    desk: &Desk,
    caller: &OneShot,
    mut fields: Value,
    why: String,
) -> Box<dyn std::error::Error> {
    fields["outcome"] = Outcome::NotSent(why.clone()).json();
    desk.record(caller, "write", fields).await;
    why.into()
}

/// `workspace`'s desk, under its lock, written as `principal`'s one-shot
/// CLI: taken before any runtime, transport or client is built, so a
/// workspace another front end holds (a TUI or an MCP server on the
/// profile), or a ledger file that can't be used (#2985), is refused with
/// nothing sent. The refusal is audited.
pub(crate) fn open(
    workspace: &Workspace,
    command: &'static str,
    principal: String,
) -> Result<Desk, Refusal> {
    let context = Context {
        profile: Some(workspace.name.clone()),
        transport: workspace.transport,
        local: workspace.local.clone(),
    };
    let desk = Desk::open(Some(&workspace.dir), context, Origin::cli(principal));
    let Some(why) = desk.missing() else {
        return Ok(desk);
    };
    let name = &workspace.name;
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
    let mut refusal = Refusal::because(reason, command, Some(Class::Write), vec![], message);
    let outcome = json!({ "result": "refused", "why": refusal.json() });
    let caller = OneShot {
        command,
        dangerous: workspace.dangerous,
        person: false,
        certs: Box::default(),
    };
    // A record that wasn't written goes with the refusal, which `main`
    // prints: no log subscriber is set up this early.
    refusal.audit = recorded_now(desk, caller, json!({ "outcome": outcome })).err();
    Err(refusal)
}

/// Record a `write` event with `fields` on `desk` now, before any runtime
/// is built, or say why it wasn't written. The audit log writes on Tokio's
/// blocking pool, so the record runs on a runtime of its own, on a thread
/// of its own.
fn recorded_now(desk: Desk, caller: OneShot, fields: Value) -> Result<(), String> {
    std::thread::spawn(move || {
        let runtime = (tokio::runtime::Builder::new_current_thread().build())
            .map_err(|e| format!("cannot start a runtime for it: {e}"))?;
        runtime.block_on(desk.try_record(&caller, "write", fields))
    })
    .join()
    .unwrap_or_else(|_| Err("its thread panicked".into()))
}

/// Record `refusal` of `preview` in the audit log: declined when the
/// person at the terminal didn't confirm it, else refused. Then return it,
/// saying why when the record wasn't written.
async fn refused(
    desk: &Desk,
    caller: &OneShot,
    preview: &Preview,
    mut refusal: Refusal,
) -> Box<dyn std::error::Error> {
    let items: Vec<Value> = preview.items.iter().map(item_json).collect();
    let tier = preview.gate.name();
    let recorded = if refusal.reason == Reason::NotConfirmed {
        let fields = json!({ "items": items, "tier": tier, "why": "not confirmed" });
        desk.try_record(caller, "declined", fields).await
    } else {
        let outcome = json!({ "result": "refused", "why": refusal.json() });
        let fields = json!({ "items": items, "tier": tier, "outcome": outcome });
        desk.try_record(caller, "write", fields).await
    };
    refusal.audit = recorded.err();
    Box::new(refusal)
}

/// The instance of the device at `address`: its Device object's identifier,
/// read by the wildcard instance, which a device answers as its own.
pub(super) async fn instance<T: TransportPort + 'static>(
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

#[cfg(test)]
#[path = "desk_tests.rs"]
mod tests;
