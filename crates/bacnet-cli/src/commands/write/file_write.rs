//! `file-write` on a profile (#3117): an AtomicWriteFile recorded in the
//! profile's audit log ([`recorded`](super::recorded)).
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
use bacnet_tool::safety::desk::Desk;
use bacnet_transport::port::TransportPort;
use serde_json::json;

use super::profile::{Workspace, WriteProfile};
use super::recorded::{Done, Recorded};
use crate::commands::cert_file::Request;
use crate::commands::file::FileWrite;
use crate::core::guard::{self, Confirm};
use crate::destination::Destination;
use crate::output::{self, OutputFormat};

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
    let sent = crate::heap::boxed(|| send(client, workspace, &desk, to, asked, &mut stdin));
    let (octets, done) = sent.await?;
    let unrecorded = done.acknowledged(Request::FileWrite)?;
    let path = asked.input_path;
    output::print_success(&format!("Wrote {octets} bytes from {path}"), format);
    if !unrecorded.is_empty() {
        output::print_error(&format!("it was written{unrecorded}"));
    }
    Ok(())
}

/// Read the ports of the device at `to`, judge `asked`, confirm it through
/// `confirm` when it is for a person only, and send it, recorded on `desk`,
/// the profile's; how many octets went, and what it came to. A refusal,
/// recorded, comes back as a boxed [`Refusal`](guard::Refusal).
pub(crate) async fn send<T: TransportPort + 'static>(
    client: &BACnetClient<T>,
    workspace: &Workspace,
    desk: &Desk,
    to: &Destination,
    asked: FileWrite<'_>,
    confirm: &mut dyn Confirm,
) -> Result<(usize, Done), Box<dyn Error>> {
    let file = asked.file()?;
    let label = object_label(file);
    let start = asked.start_position;
    let fields = json!({ "file": label, "start": start });
    let request = (Request::FileWrite, file);
    let mut write = Recorded::new(client, (workspace, desk), to, request, fields, confirm);
    let why = write.judge().await?;
    let data = std::fs::read(asked.input_path)?;
    let octets = data.len();
    write.fields["octets"] = json!(octets);
    if let Some(why) = why {
        let what = format!("{octets} octets into {label} at {start}");
        write.confirm(why, &what, confirm).await?;
    }
    let done = write.send(|| asked.send(client, to, data)).await?;
    Ok((octets, done))
}
