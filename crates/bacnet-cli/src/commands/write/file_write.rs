//! `file-write` on a profile (#3117): an AtomicWriteFile recorded in the
//! profile's audit log as `sending` before it goes, and not sent when that
//! record can't be written (#2969), its outcome recorded after, as the
//! `sc-cert` steps are. Nothing goes in the ledger: a File's old contents
//! aren't read, so nothing could put them back.
//!
//! The device's Network Ports are read first. A File a BACnet/SC port
//! names is refused, pointing at `sc-cert stage`, which writes a port's
//! certificate Files. A File on a device whose ports can't be read is for a
//! person only: it goes once the device instance is typed at a terminal,
//! with the reason shown, and is refused off one; after that wait the
//! ports are read again, and a File they now name is refused as above. A
//! File on a device that names none goes as before, recorded.

use std::error::Error;

use bacnet_client::client::BACnetClient;
use bacnet_ops::label::object_label;
use bacnet_ops::limits::RequestLimits;
use bacnet_ops::target::AddressStyle;
use bacnet_tool::safety::desk::Desk;
use bacnet_tool::safety::{Outcome, Tier, certs};
use bacnet_transport::port::TransportPort;
use serde_json::{Value, json};

use super::desk::{OneShot, instance};
use super::profile::{Workspace, WriteProfile};
use super::sc_cert::recorded_first;
use crate::commands::file::{FileWrite, Profile, person_only};
use crate::core::guard::{self, Confirm, Policy, Reason, Refusal};
use crate::destination::Destination;
use crate::output::{self, OutputFormat};

/// The command's name, on its audit records and refusals.
const COMMAND: &str = "file-write";

/// What a recorded `file-write` came to.
#[derive(Debug)]
pub(crate) struct Done {
    /// The octets sent.
    pub(crate) octets: usize,
    /// How its request ended.
    pub(crate) outcome: Outcome,
    /// Why its outcome wasn't recorded in the audit log, when it wasn't.
    pub(crate) audit: Option<String>,
}

/// Run `asked` on `profile`, which the write guard loaded, and print what
/// it came to.
pub(crate) async fn run<T: TransportPort + 'static>(
    client: &BACnetClient<T>,
    profile: &WriteProfile,
    to: &Destination,
    asked: FileWrite<'_>,
    format: OutputFormat,
) -> Result<(), Box<dyn Error>> {
    // Back in the profile when the loan drops, as a write's.
    let desk = profile.lend()?;
    let mut stdin = guard::Stdin;
    let workspace = &profile.workspace;
    let done = crate::heap::boxed(|| send(client, workspace, &desk, to, asked, &mut stdin)).await?;
    let unrecorded = (done.audit.as_ref())
        .map(|why| format!("; it was not recorded in the audit log: {why}"))
        .unwrap_or_default();
    if done.outcome != Outcome::Ack {
        let outcome = done.outcome.describe();
        return Err(format!("{COMMAND}: {outcome}{unrecorded}").into());
    }
    let path = asked.input_path;
    output::print_success(&format!("Wrote {} bytes from {path}", done.octets), format);
    if !unrecorded.is_empty() {
        output::print_error(&format!("it was written{unrecorded}"));
    }
    Ok(())
}

/// Read the ports of the device at `to`, judge `asked`, confirm it through
/// `confirm` when it is for a person only, and send it, recorded on `desk`,
/// the profile's. A refusal, recorded, comes back as a boxed [`Refusal`].
pub(crate) async fn send<T: TransportPort + 'static>(
    client: &BACnetClient<T>,
    workspace: &Workspace,
    desk: &Desk,
    to: &Destination,
    asked: FileWrite<'_>,
    confirm: &mut dyn Confirm,
) -> Result<Done, Box<dyn Error>> {
    let caller = OneShot {
        command: COMMAND,
        dangerous: workspace.dangerous,
        person: confirm.interactive(),
        certs: Box::default(),
    };
    let file = asked.file()?;
    let mut fields = json!({ "file": object_label(file), "start": asked.start_position });
    if let Some(device) = to.instance {
        fields["device"] = json!(device);
    }
    let rate = RequestLimits::new(0);
    let named = certs::read(client, &rate, &to.address, to.instance).await;
    let why = certs::judged(file, named.as_deref().map_err(|why| *why));
    if why == Some(certs::CERTIFICATE_FILE) {
        let refusal = person_only(file, certs::CERTIFICATE_FILE, Profile::Piped);
        return Err(refuse(desk, &caller, fields, refusal).await);
    }
    let data = std::fs::read(asked.input_path)?;
    let octets = data.len();
    fields["octets"] = json!(octets);
    if let Some(why) = why {
        if !confirm.interactive() {
            let refusal = person_only(file, why, Profile::Piped);
            return Err(refuse(desk, &caller, fields, refusal).await);
        }
        let style = AddressStyle::of(client.transport());
        let device = match to.instance {
            Some(device) => device,
            None => match instance(client, &rate, &to.address, style).await {
                Ok(device) => device,
                Err(why) => return Err(unread(desk, &caller, fields, why).await),
            },
        };
        fields["device"] = json!(device);
        let at = to.address.styled(style);
        // The prompt shows the reason; `confirm_tier` shows it only off a
        // terminal.
        let shown = || {
            let label = object_label(file);
            let start = asked.start_position;
            format!(
                "{COMMAND}: {octets} octets into {label} at {start}, device {device} ({at})\n\
                 For a person only: {why}"
            )
        };
        // Never on --yes: a person types the instance.
        let policy = Policy {
            allow_write: true,
            yes: false,
            accept: None,
        };
        let checked = guard::confirm_tier(
            COMMAND,
            (Tier::T3, Some(why)),
            device,
            policy,
            confirm,
            shown,
        );
        match checked {
            Err(refusal) => return Err(refuse(desk, &caller, fields, refusal).await),
            // Confirmed after a wait: the ports are read again, as a
            // `write` confirmed here is, and a File they now name goes by
            // `sc-cert stage`. Unlearnable again, it goes: the person has
            // just confirmed that.
            Ok(true) => {
                let named = certs::read(client, &rate, &to.address, Some(device)).await;
                let now = certs::judged(file, named.as_deref().map_err(|why| *why));
                if now == Some(certs::CERTIFICATE_FILE) {
                    let refusal = person_only(file, certs::CERTIFICATE_FILE, Profile::Piped);
                    return Err(refuse(desk, &caller, fields, refusal).await);
                }
            }
            Ok(false) => {}
        }
    }
    let sending = || asked.send(client, to, data);
    let result = match recorded_first(desk, &caller, fields.clone(), sending).await {
        Ok(result) => result,
        Err(why) => {
            let why = format!("it could not be recorded first, so it was not sent: {why}");
            return Err(format!("{COMMAND}: {why}").into());
        }
    };
    let outcome = Outcome::of(&result);
    let mut record = fields;
    record["outcome"] = outcome.json();
    let audit = desk.try_record(&caller, COMMAND, record).await.err();
    Ok(Done {
        octets,
        outcome,
        audit,
    })
}

/// Record a `file-write` not sent because a read failed, saying `why`,
/// with `fields`, on `desk`, and return `why` as the error, saying whether
/// it was recorded.
async fn unread(desk: &Desk, caller: &OneShot, mut fields: Value, why: String) -> Box<dyn Error> {
    fields["outcome"] = Outcome::NotSent(why.clone()).json();
    let unrecorded = (desk.try_record(caller, COMMAND, fields).await.err())
        .map(|e| format!("; it was not recorded in the audit log: {e}"))
        .unwrap_or_default();
    format!("{COMMAND}: {why}{unrecorded}").into()
}

/// Record `refusal`, with `fields`, on `desk`: as declined when it wasn't
/// confirmed, as refused otherwise. It comes back boxed, saying whether it
/// was recorded.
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
