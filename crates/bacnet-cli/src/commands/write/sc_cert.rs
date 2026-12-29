//! `sc-cert` (#2852): a BACnet/SC port's certificates staged, validated
//! and activated from the command line, one step a command, through the
//! calls of [`bacnet_ops::sc_port`] on the profile's desk, as `write` goes
//! through it ([`super::desk`]).
//!
//! Every step is for a person only: it goes once the device instance is
//! typed at a terminal, and neither `--yes` nor `--accept-tier` covers it.
//! A certificate is checked before any request is sent, discovery
//! included. Every step reads its port first; an activation with nothing
//! pending on it sends nothing. Each step is recorded as `sending` in the
//! profile's audit log before its first write and is not sent when that
//! record can't be written (#2969); its outcome is recorded after. Nothing
//! goes in the ledger, as no step can be reverted from here. The records
//! name the port, the File, the certificate's SHA-256 and whether a
//! password went, never the File's text or the password.

use std::error::Error;
use std::future::Future;
use std::path::Path;
use std::sync::Arc;

use bacnet_client::client::BACnetClient;
use bacnet_ops::label::object_label;
use bacnet_ops::limits::RequestLimits;
use bacnet_ops::sc_port::{CertificateSlot, ScPortFault, ScPortFiles};
use bacnet_ops::{Client, Device, OpsError};
use bacnet_tool::class::Class;
use bacnet_tool::safety::desk::{Caller, Desk};
use bacnet_tool::safety::{Outcome, Tier, tiers};
use bacnet_transport::port::TransportPort;
use bacnet_types::enums::{ErrorClass, ErrorCode, ObjectType, PropertyIdentifier};
use bacnet_types::error::RemoteError;
use bacnet_types::primitives::ObjectIdentifier;
use serde_json::{Value, json};

use super::desk::{OneShot, blocked, for_a_person};
use super::profile::Workspace;
use crate::args::{Cli, Command, ScCertStep};
use crate::core::guard::{self, Confirm, Policy, Reason, Refusal};
use crate::output::OutputFormat;

/// The command's name, on its audit records and refusals.
const COMMAND: &str = "sc-cert";

/// What a step came to.
#[derive(Debug)]
pub(crate) struct Done {
    /// The device's instance.
    pub(crate) device: u32,
    /// `stage`, `validate` or `activate`.
    pub(crate) step: &'static str,
    /// How its request ended.
    pub(crate) outcome: Outcome,
    /// What it says besides, as an object: the octets staged, what a File
    /// a stage stopped in holds, the verdict or why it wasn't read.
    pub(crate) said: Value,
    /// Why its outcome wasn't recorded in the audit log, when it wasn't.
    pub(crate) audit: Option<String>,
}

/// Run `cli`'s `sc-cert` step on the profile the write guard loaded, and
/// print what it came to.
pub(crate) async fn run<T: TransportPort + 'static>(
    client: &Arc<BACnetClient<T>>,
    cli: &Cli,
    format: OutputFormat,
) -> Result<(), Box<dyn Error>> {
    let Some(Command::ScCert { step }) = &cli.command else {
        return Err("sc-cert runs its own command line".into());
    };
    let profile = (cli.write_profile.as_deref())
        .ok_or("sc-cert runs on the profile the write guard loaded")?;
    // Back in the profile when the loan drops, as a write's.
    let desk = profile.lend()?;
    let mut stdin = guard::Stdin;
    let workspace = &profile.workspace;
    let done = crate::heap::boxed(|| send(client, workspace, &desk, step, &mut stdin)).await?;
    print(&done, format)
}

/// Check `step`, find its device and port through `client`, confirm it
/// through `confirm`, and send it, recorded on `desk`, the profile's. A
/// refusal, recorded, comes back as a boxed [`Refusal`]; a step that
/// couldn't be read for comes back as an error, recorded as not sent.
pub(crate) async fn send<T: TransportPort + 'static>(
    client: &Arc<BACnetClient<T>>,
    workspace: &Workspace,
    desk: &Desk,
    step: &ScCertStep,
    confirm: &mut dyn Confirm,
) -> Result<Done, Box<dyn Error>> {
    let caller = OneShot {
        command: COMMAND,
        dangerous: workspace.dangerous,
        person: confirm.interactive(),
        certs: Box::default(),
    };
    let mut fields = json!({ "step": step.name(), "port": step.port() });
    let pem = match step {
        ScCertStep::Stage { slot, pem, .. } => {
            fields["slot"] = json!(slot.name());
            match certificate(*slot, pem) {
                Ok((pem, sha256)) => {
                    fields["sha256"] = json!(bacnet_types::hex::Hex::lower(&sha256).to_string());
                    Some(pem)
                }
                Err(why) => {
                    let message = format!("{COMMAND} stage: {why}; nothing was sent");
                    return Err(refuse(desk, &caller, fields, blocked(COMMAND, message)).await);
                }
            }
        }
        _ => None,
    };
    if let Some(refusal) = refusal(step, &caller, confirm.interactive()) {
        return Err(refuse(desk, &caller, fields, refusal).await);
    }
    let rate = Arc::new(RequestLimits::new(0));
    let ops = Client::new(Arc::clone(client), rate);
    let found = crate::heap::boxed(|| found(&ops, step)).await;
    let (device, instance, files, local) = match found {
        Ok(found) => found,
        Err(why) => return Err(unsent(desk, &caller, fields, why).await),
    };
    fields["device"] = json!(instance);
    if let ScCertStep::Stage { slot, .. } = step {
        fields["file"] = json!(object_label(files.file(*slot)));
    }
    // An activation with nothing pending puts nothing in force, and sends
    // no password for it. A port that doesn't say goes to the device.
    if let ScCertStep::Activate { .. } = step
        && files.changes_pending == Some(false)
    {
        let why = format!(
            "network-port {} has no pending changes, so there is nothing to activate",
            step.port()
        );
        return Err(unsent(desk, &caller, fields, why).await);
    }
    // Present when one went, written as `[redacted]`, as the TUI's.
    if let ScCertStep::Activate { password, .. } = step
        && password.value().is_some()
    {
        fields["password"] = json!(true);
    }
    let warning = hub_warning(workspace.transport, local, step);
    let shown = || preview(step, instance, &fields, warning.as_deref());
    // Never on --accept-tier: a person types the instance.
    let policy = Policy {
        allow_write: true,
        yes: false,
        accept: None,
    };
    let checked = guard::confirm_tier(
        COMMAND,
        (Tier::T3, why(step)),
        instance,
        policy,
        confirm,
        shown,
    );
    if let Err(refusal) = checked {
        return Err(refuse(desk, &caller, fields, refusal).await);
    }
    let sending = || sent(&device, step, &files, pem.as_deref());
    let (outcome, said) = match recorded_first(desk, &caller, fields.clone(), sending).await {
        Ok(sent) => sent,
        Err(why) => {
            let why = format!("it could not be recorded first, so it was not sent: {why}");
            return Err(format!("{COMMAND} {}: {why}", step.name()).into());
        }
    };
    let mut record = fields;
    record["outcome"] = outcome.json();
    for (key, value) in said.as_object().into_iter().flatten() {
        record[key] = value.clone();
    }
    let audit = desk.try_record(&caller, COMMAND, record).await.err();
    Ok(Done {
        device: instance,
        step: step.name(),
        outcome,
        said,
        audit,
    })
}

/// Record `fields` on `desk` as `sending`, then run `send`; when the record
/// can't be written, `send` never runs, and why comes back (#2969).
pub(super) async fn recorded_first<F: Future>(
    desk: &Desk,
    caller: &dyn Caller,
    fields: Value,
    send: impl FnOnce() -> F,
) -> Result<F::Output, String> {
    desk.try_record(caller, "sending", fields).await?;
    Ok(send().await)
}

/// The certificate at `path` for `slot`, and its SHA-256: one certificate
/// of the slot's kind, which its TLS library parses, refused otherwise
/// before anything is read from or sent to a device. Only a regular file is
/// read, and no more of it than a certificate File takes, so a pipe or a
/// device file is refused rather than read without end.
#[cfg(feature = "sc-tls")]
fn certificate(slot: CertificateSlot, path: &Path) -> Result<(Vec<u8>, [u8; 32]), String> {
    use std::io::Read;

    use bacnet_types::sc_port::MAX_CERTIFICATE_PEM_OCTETS as MAX;
    let shown = || crate::output::screen(&path.display().to_string());
    let failed = |e: std::io::Error| format!("{}: {e}", shown());
    // Opened without waiting for a FIFO's other end, and the open file is
    // what is checked, so a path swapped after a look can't stall it.
    let file = crate::tui::profile::checks::open_regular(path)
        .map_err(|why| format!("{} {why}", shown()))?;
    let mut pem = Vec::new();
    file.take(MAX as u64 + 1)
        .read_to_end(&mut pem)
        .map_err(failed)?;
    if pem.len() > MAX {
        return Err(format!(
            "{} holds more than {MAX} octets, the most a certificate File takes",
            shown()
        ));
    }
    let sha256 = bacnet_ops::sc_port::check_certificate(slot, &pem)
        .map_err(|fault| format!("{}: {fault}", shown()))?;
    Ok((pem, sha256))
}

/// Without `sc-tls` no TLS library checks the certificate, so none is sent.
#[cfg(not(feature = "sc-tls"))]
fn certificate(_: CertificateSlot, _: &Path) -> Result<(Vec<u8>, [u8; 32]), String> {
    Err(
        "staging needs the 'sc-tls' feature, whose TLS library checks the certificate before \
         it is sent; rebuild with: cargo install bacnet-cli --features tui,sc-tls"
            .into(),
    )
}

/// Why `step` may not go now, before anything is read: a port instance no
/// Network Port can have, stdin not a terminal, or an activation on a
/// profile that doesn't allow device management.
fn refusal(step: &ScCertStep, caller: &OneShot, interactive: bool) -> Option<Refusal> {
    let name = step.name();
    let port = step.port();
    if ObjectIdentifier::new(ObjectType::NETWORK_PORT, port).is_err() {
        let message =
            format!("{COMMAND} {name}: no Network Port has instance {port}; nothing was sent");
        return Some(blocked(COMMAND, message));
    }
    if !interactive {
        let why = why(step).unwrap_or_default();
        return Some(for_a_person(
            COMMAND,
            format!("{name} is for a person only: {why}"),
        ));
    }
    let activate = matches!(step, ScCertStep::Activate { .. });
    if activate && !caller.level().permits(Class::DeviceManagement) {
        let message = format!(
            "{COMMAND} activate reinitializes the device, which needs a profile with dangerous = \
             true in its [safety] table; nothing was sent"
        );
        return Some(blocked(COMMAND, message));
    }
    None
}

/// Why `step` is for a person only. A validation is a write of the
/// port's Command, whose reason the tier table gives.
fn why(step: &ScCertStep) -> Option<&'static str> {
    match step {
        ScCertStep::Stage { .. } => Some(
            "the port's BACnet/SC connections are checked with the certificates in its Files \
             once they are activated",
        ),
        ScCertStep::Validate { .. } => {
            tiers::reach(ObjectType::NETWORK_PORT, PropertyIdentifier::COMMAND).person_only()
        }
        ScCertStep::Activate { .. } => Some(
            "it restarts the device's BACnet/SC connections under its pending changes, which \
             can't be undone from here",
        ),
    }
}

/// The device `step` names, its instance, its port as read now, and
/// whether it is on the client's own network.
async fn found<T: TransportPort + 'static>(
    ops: &Client<T>,
    step: &ScCertStep,
) -> Result<(Device<T>, u32, ScPortFiles, bool), String> {
    let to = crate::resolve_destination(ops.low_level(), &step.at().target)
        .await
        .map_err(|e| e.to_string())?;
    let device = ops
        .device(to.address.clone())
        .await
        .map_err(|e| e.to_string())?;
    let instance = match to.instance {
        Some(instance) => instance,
        None => device.resolve_instance().await.map_err(|e| e.to_string())?,
    };
    let port =
        ObjectIdentifier::new(ObjectType::NETWORK_PORT, step.port()).map_err(|e| e.to_string())?;
    let files = device.sc_port(port).await.map_err(|e| e.to_string())?;
    Ok((device, instance, files, to.address.is_local()))
}

/// Send `step` to `device`: its outcome, and what it says besides. A
/// stage that failed after its File may have been emptied says what the
/// File holds: `empty`, or `unknown` when a request wasn't confirmed. A
/// validation's verdict comes with it, or why it couldn't be read once the
/// Command was taken.
async fn sent<T: TransportPort + 'static>(
    device: &Device<T>,
    step: &ScCertStep,
    files: &ScPortFiles,
    pem: Option<&[u8]>,
) -> (Outcome, Value) {
    match step {
        #[cfg(feature = "sc-tls")]
        ScCertStep::Stage { slot, .. } => {
            let pem = pem.unwrap_or_default();
            match device.stage_sc_certificate(files, *slot, pem).await {
                Ok(staged) => (Outcome::Ack, json!({ "octets": staged.octets })),
                Err(OpsError::ScPort(ScPortFault::Emptied { source, .. })) => {
                    (outcome(&source), json!({ "file_state": "empty" }))
                }
                Err(OpsError::ScPort(ScPortFault::MayBeEmpty { source, .. })) => {
                    (outcome(&source), json!({ "file_state": "unknown" }))
                }
                Err(
                    error @ OpsError::ScPort(
                        ScPortFault::Unsendable { .. } | ScPortFault::OtherDevice { .. },
                    ),
                ) => (Outcome::NotSent(error.to_string()), json!({})),
                Err(error) => (outcome(&error), json!({})),
            }
        }
        // Without `sc-tls` a stage is refused before it is read for.
        #[cfg(not(feature = "sc-tls"))]
        ScCertStep::Stage { .. } => {
            let _ = pem;
            let why = "staging needs the 'sc-tls' feature".to_string();
            (Outcome::NotSent(why), json!({}))
        }
        ScCertStep::Validate { .. } => match device.validate_sc_port(files.port).await {
            Ok(validation) => {
                let verdict = &validation.verdict;
                let said = json!({ "verdict": verdict.to_string(), "passed": verdict.passed() });
                (Outcome::Ack, said)
            }
            Err(OpsError::ScPort(ScPortFault::VerdictUnread { source, .. })) => (
                Outcome::Ack,
                json!({ "verdict_unread": source.to_string() }),
            ),
            Err(error) => (outcome(&error), json!({})),
        },
        ScCertStep::Activate { password, .. } => {
            match device.activate_changes(password.value()).await {
                Ok(_) => (Outcome::Ack, json!({})),
                Err(error) => (outcome(&error), json!({})),
            }
        }
    }
}

/// A high-level call's error as the audit log's outcome, as
/// [`Outcome::of`] takes a low-level one: a refusal by the device's policy,
/// another refusal, no answer, a request held back here and not sent, or a
/// failure whose effect isn't known.
fn outcome(error: &OpsError) -> Outcome {
    const DENIED: RemoteError = RemoteError::Error {
        class: ErrorClass::SERVICES,
        code: ErrorCode::SERVICE_REQUEST_DENIED,
    };
    match error.remote() {
        Some(DENIED) => Outcome::Denied,
        Some(remote) => Outcome::Refused(remote),
        None if error.timed_out() => Outcome::Timeout,
        None if matches!(error, OpsError::Together(_)) => Outcome::NotSent(error.to_string()),
        None => Outcome::Failed(error.to_string()),
    }
}

/// What a person is warned of before a step when the way to the device may
/// go through a BACnet/SC hub: the profile's own link is one, or the device
/// is on another network.
fn hub_warning(transport: &str, local: bool, step: &ScCertStep) -> Option<String> {
    let way = match (transport, local) {
        ("SC", _) => "this profile reaches the device through a BACnet/SC hub",
        (_, false) => {
            "the device is on another network, and the way there may go through a BACnet/SC hub"
        }
        _ => return None,
    };
    let then = match step {
        ScCertStep::Activate { .. } => {
            "the activation restarts the device's BACnet/SC connections, and if they fail under \
             the new certificates the device can't be reached that way, which can't be undone \
             from here"
        }
        _ => {
            "what is staged takes effect at an activation, which restarts the device's BACnet/SC connections"
        }
    };
    Some(format!("warning: {way}; {then}"))
}

/// What a person is shown before typing the instance.
fn preview(step: &ScCertStep, instance: u32, fields: &Value, warning: Option<&str>) -> String {
    let text = |key: &str| fields[key].as_str().unwrap_or("?").to_string();
    let port = step.port();
    let mut shown = match step {
        ScCertStep::Stage { slot, .. } => format!(
            "{COMMAND} stage: device {instance}, network-port {port}: the {slot} certificate File \
             ({}) is emptied, then takes the certificate with SHA-256 {}",
            text("file"),
            text("sha256"),
        ),
        ScCertStep::Validate { .. } => format!(
            "{COMMAND} validate: device {instance}, network-port {port}: the device checks the \
             port's pending changes and gives its verdict"
        ),
        ScCertStep::Activate { .. } => format!(
            "{COMMAND} activate: device {instance} is reinitialized with ACTIVATE_CHANGES: the \
             pending changes of network-port {port}, and of every other port, take effect"
        ),
    };
    if let Some(warning) = warning {
        shown.push('\n');
        shown.push_str(warning);
    }
    shown
}

/// Record `refusal` of a step with `fields`: declined when the person at
/// the terminal didn't confirm it, else refused. Then return it, saying
/// why when the record wasn't written.
async fn refuse(
    desk: &Desk,
    caller: &OneShot,
    mut fields: Value,
    mut refusal: Refusal,
) -> Box<dyn Error> {
    let recorded = if refusal.reason == Reason::NotConfirmed {
        fields["why"] = json!("not confirmed");
        desk.try_record(caller, "declined", fields).await
    } else {
        fields["outcome"] = json!({ "result": "refused", "why": refusal.json() });
        desk.try_record(caller, COMMAND, fields).await
    };
    refusal.audit = recorded.err();
    Box::new(refusal)
}

/// Record a step that couldn't be read for as not sent, and return `why`.
async fn unsent(desk: &Desk, caller: &OneShot, mut fields: Value, why: String) -> Box<dyn Error> {
    let name = fields["step"].as_str().unwrap_or_default().to_string();
    fields["outcome"] = Outcome::NotSent(why.clone()).json();
    desk.record(caller, COMMAND, fields).await;
    format!("{COMMAND} {name}: {why}; nothing was sent").into()
}

/// Print what `done` came to. A step the device didn't take, a File it
/// may have left empty, a failed verdict and one that couldn't be read are
/// errors.
fn print(done: &Done, format: OutputFormat) -> Result<(), Box<dyn Error>> {
    let Done { device, step, .. } = done;
    let unrecorded = (done.audit.as_ref())
        .map(|why| format!("; it was not recorded in the audit log: {why}"))
        .unwrap_or_default();
    if done.outcome != Outcome::Ack {
        let file = match done.said["file_state"].as_str() {
            Some("empty") => {
                "; the File was emptied first and is empty now: stage a certificate in it again"
            }
            Some(_) => {
                "; the File may be empty, as whether the device carried out the request is not \
                 known: stage the certificate again"
            }
            None => "",
        };
        let outcome = done.outcome.describe();
        return Err(
            format!("{COMMAND} {step} on device {device}: {outcome}{file}{unrecorded}").into(),
        );
    }
    if let Some(why) = done.said["verdict_unread"].as_str() {
        return Err(format!(
            "{COMMAND} validate on device {device}: the device took validate-changes, but its \
             verdict could not be read: {why}{unrecorded}"
        )
        .into());
    }
    if done.said["passed"] == false {
        let verdict = done.said["verdict"].as_str().unwrap_or_default();
        return Err(format!("{COMMAND} validate on device {device}: {verdict}{unrecorded}").into());
    }
    match format {
        OutputFormat::Table => {
            println!("{}", crate::output::success_text("OK", format));
            if let Some(verdict) = done.said["verdict"].as_str() {
                println!("  {}", crate::output::screen(verdict));
            }
            if !unrecorded.is_empty() {
                crate::output::print_error(&format!("{COMMAND} {step} was sent{unrecorded}"));
            }
        }
        OutputFormat::Json => {
            let mut body = json!({
                "status": "ok",
                "message": "OK",
                "device": device,
                "step": step,
                "outcome": done.outcome.json(),
            });
            for (key, value) in done.said.as_object().into_iter().flatten() {
                body[key] = value.clone();
            }
            if let Some(why) = &done.audit {
                body["audit"] = json!(why);
            }
            println!("{}", bacnet_ops::format::json::pretty(&body)?);
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "sc_cert_tests.rs"]
pub(crate) mod tests;
