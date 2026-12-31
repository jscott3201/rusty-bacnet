//! `delete-object` on a profile (#3130): a DeleteObject recorded in the
//! profile's audit log ([`recorded`](super::recorded)).
//!
//! For a File the device's Network Ports are read first, as for a
//! `file-write`: one a BACnet/SC port names is refused, and one on a device
//! whose ports can't be read goes from a person alone, once the device
//! instance is typed at a terminal, and the ports are read again after
//! that wait. Any other object goes with nothing read, recorded.

use std::error::Error;

use bacnet_client::client::BACnetClient;
use bacnet_ops::label::object_label;
use bacnet_tool::safety::desk::Desk;
use bacnet_transport::port::TransportPort;
use bacnet_types::primitives::ObjectIdentifier;
use serde_json::json;

use super::profile::{Workspace, WriteProfile};
use super::recorded::{Done, Recorded};
use crate::commands::cert_file::Request;
use crate::commands::device;
use crate::core::guard::{self, Confirm};
use crate::destination::Destination;
use crate::output::{self, OutputFormat};

/// Delete `object` on `profile`, which the write guard loaded, and print
/// what it came to.
pub(crate) async fn run<T: TransportPort + 'static>(
    client: &BACnetClient<T>,
    profile: &WriteProfile,
    to: &Destination,
    object: ObjectIdentifier,
    format: OutputFormat,
) -> Result<(), Box<dyn Error>> {
    // Back in the profile when the loan drops, as a write's.
    let desk = profile.lend()?;
    let mut stdin = guard::Stdin;
    let workspace = &profile.workspace;
    let sent = crate::heap::boxed(|| send(client, workspace, &desk, to, object, &mut stdin));
    let unrecorded = sent.await?.acknowledged(Request::DeleteObject)?;
    device::print_deleted(object, format);
    if !unrecorded.is_empty() {
        output::print_error(&format!("it was deleted{unrecorded}"));
    }
    Ok(())
}

/// Judge the deletion of `object` on the device at `to` by its ports, when
/// it is a File, confirm it through `confirm` when it is for a person only,
/// and send it, recorded on `desk`, the profile's. A refusal, recorded,
/// comes back as a boxed [`Refusal`](guard::Refusal).
pub(crate) async fn send<T: TransportPort + 'static>(
    client: &BACnetClient<T>,
    workspace: &Workspace,
    desk: &Desk,
    to: &Destination,
    object: ObjectIdentifier,
    confirm: &mut dyn Confirm,
) -> Result<Done, Box<dyn Error>> {
    let label = object_label(object);
    let fields = json!({ "object": label });
    let request = (Request::DeleteObject, object);
    let mut deletion = Recorded::new(client, (workspace, desk), to, request, fields, confirm);
    if let Some(why) = deletion.judge().await? {
        let what = format!("delete {label}");
        deletion.confirm(why, &what, confirm).await?;
    }
    deletion.send(|| to.delete_object(client, object)).await
}
