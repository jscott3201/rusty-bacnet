//! The desk's reads before a change, and its checks of who may send it:
//! each target's pre-image, and for a write that reaches a File's contents
//! which Files its device's BACnet/SC ports name ([`certs`], #3117), then
//! the plan; a write or revert for a person only refused for any other
//! caller; and what the session knows of a device's ports dropped once the
//! tool may have changed them.

use std::sync::atomic::AtomicBool;

use bacnet_client::client::BACnetClient;
use bacnet_ops::DeviceAddress;
use bacnet_ops::client::Wanted;
use bacnet_ops::limits::RequestLimits;
use bacnet_ops::raw::{Halt, Reader, failed_locally, unreachable};
use bacnet_transport::port::TransportPort;
use bacnet_types::enums::{ObjectType, PropertyIdentifier};

use super::super::certs::{self, CertFiles};
use super::super::ledger::{Entry, Ledger, Origin, Place};
use super::super::plan::{self, PRE_READ, PreRead};
use super::super::{Gate, Preview, WriteSpec, tiers};
use super::{Caller, Unplanned};

/// Read what `specs` need and plan them, the slots the writer `ledger`
/// names holds there counted as ours (a front end without the workspace's
/// lock reads the file); another writer's are another commander's (#2988).
/// Every spec names one device at one address, where the pre-images are
/// read, and where a write that reaches a File's contents learns which
/// Files the device's BACnet/SC ports name, through the caller's
/// [`Caller::cert_files`]: such a write to one of them, or to any File
/// when they can't be learned, is for a person only (#3117). Stops once
/// the caller goes.
///
/// Writes the ledger couldn't record are refused here, before anyone is
/// asked to confirm them ([`Unplanned::Unrecordable`], #3332), by the check
/// the save makes just before a write goes: one it can't record refuses
/// a whole batch, as the save does. A blocked change, or one for a person
/// only that `caller` isn't, is left to that refusal, which the front end
/// makes.
pub async fn prepare<T: TransportPort + 'static>(
    client: &BACnetClient<T>,
    rate: &RequestLimits,
    caller: &dyn Caller,
    specs: &[WriteSpec],
    batch: bool,
    dangerous: bool,
    ledger: Option<(&Ledger, &Origin)>,
) -> Result<Preview, Unplanned> {
    let (preview, place) = read(client, rate, caller, specs, batch, dangerous, ledger).await?;
    let refused =
        matches!(preview.gate, Gate::Blocked(_)) || for_a_person(caller, &preview).is_some();
    if let Some((ledger, writer)) = ledger.filter(|_| !refused)
        && let Err(why) = ledger.recordable(&preview.items, place, writer)
    {
        let preview = Box::new(preview);
        return Err(Unplanned::Unrecordable { preview, why });
    }
    Ok(preview)
}

/// The reads and the plan of [`prepare`], and how `ledger` places the
/// writes, without asking whether it can record them.
pub(super) async fn read<T: TransportPort + 'static>(
    client: &BACnetClient<T>,
    rate: &RequestLimits,
    caller: &dyn Caller,
    specs: &[WriteSpec],
    batch: bool,
    dangerous: bool,
    ledger: Option<(&Ledger, &Origin)>,
) -> Result<(Preview, Place), Unplanned> {
    let refused = |why: &str| Unplanned::Refused(why.into());
    let first = specs.first().ok_or_else(|| refused("nothing to write"))?;
    let (address, device) = (&first.address, first.device);
    if specs
        .iter()
        .any(|spec| spec.device != device || spec.address != *address)
    {
        return Err(refused("a batch goes to one device"));
    }
    let cancel = AtomicBool::new(false);
    let mut reader = Reader {
        client,
        device: address.clone(),
        instance: Some(device),
        rate,
        cancel: &cancel,
        rpm: true,
    };
    let mut reads = Vec::with_capacity(specs.len());
    for spec in specs {
        let mut wanted = PRE_READ.to_vec();
        if !wanted.contains(&spec.property) && spec.index.is_none() {
            wanted.push(spec.property);
        }
        let read = tokio::select! {
            biased;
            () = caller.going() => return Err(Unplanned::Unread("the session ended".into())),
            read = reader.properties(spec.object, Wanted::List(&wanted)) => read,
        };
        let rows = match read {
            Ok((rows, _)) => rows,
            Err(Halt::Device(error)) => {
                return Err(Unplanned::Unread(format!(
                    "reading {}: {error}",
                    spec.object
                )));
            }
            Err(Halt::Cancelled) => return Err(Unplanned::Unread("cancelled".into())),
        };
        // An indexed write's pre-image is its element, read alone.
        // Index 0 (a resize) has no pre-image to read.
        let element = match spec.index {
            None | Some(0) => None,
            Some(index) => {
                let read = tokio::select! {
                    biased;
                    () = caller.going() => return Err(Unplanned::Unread("the session ended".into())),
                    read = reader.rp(spec.object, spec.property, Some(index)) => read,
                };
                Some(match read {
                    Ok(bytes) => Ok(bytes),
                    Err(Halt::Device(error)) if unreachable(&error) || failed_locally(&error) => {
                        return Err(Unplanned::Unread(format!(
                            "reading {}: {error}",
                            spec.object
                        )));
                    }
                    Err(Halt::Device(error)) => Err(error.to_string()),
                    Err(Halt::Cancelled) => return Err(Unplanned::Unread("cancelled".into())),
                })
            }
        };
        reads.push(PreRead {
            rows,
            element,
            person_only: None,
        });
    }
    raise(client, rate, caller, specs, &mut reads).await?;
    let place = place(client, ledger.map(|(l, _)| l), address, device).await;
    let ours = |spec: &WriteSpec, priority, now: &[u8]| {
        ledger.is_some_and(|(l, writer)| l.owns(spec, priority, now, place, writer))
    };
    let preview = plan::preview(specs, &reads, ours, dangerous, batch);
    Ok((preview.map_err(Unplanned::Refused)?, place))
}

/// Raise each of `specs` that reaches a File's contents to a person only
/// when its device's BACnet/SC ports name the File, or can't be learned
/// (#3117), in its read of `reads`: one read of the device's ports for the
/// lot, the caller's known answer when it has one. A write already for a
/// person only by the table reads nothing more. Stops once the caller goes.
async fn raise<T: TransportPort + 'static>(
    client: &BACnetClient<T>,
    rate: &RequestLimits,
    caller: &dyn Caller,
    specs: &[WriteSpec],
    reads: &mut [PreRead],
) -> Result<(), Unplanned> {
    let reaching = |spec: &WriteSpec| {
        let (object_type, property) = (spec.object.object_type(), spec.property);
        certs::reached(object_type, property)
            && tiers::reach(object_type, property).person_only().is_none()
    };
    let Some(first) = specs.iter().find(|spec| reaching(spec)) else {
        return Ok(());
    };
    // A caller without a session's memory reads for this preview alone.
    let once = CertFiles::new();
    let known = caller.cert_files().unwrap_or(&once);
    let named = tokio::select! {
        biased;
        () = caller.going() => return Err(Unplanned::Unread("the session ended".into())),
        named = known.named(client, rate, &first.address, first.device) => named,
    };
    for (spec, read) in specs.iter().zip(reads) {
        if reaching(spec) {
            read.person_only = certs::judged(spec.object, named.as_deref());
        }
    }
    Ok(())
}

/// Why `preview` may not go for `caller`: a write in it is for a person
/// only ([`Preview::person_only`]), and the caller isn't one (#3117).
/// Checked again just before sending, whatever approved it.
pub(super) fn for_a_person(caller: &dyn Caller, preview: &Preview) -> Option<String> {
    if caller.person() {
        return None;
    }
    let (item, why) = preview.person_only()?;
    Some(format!("{} is for a person only: {why}", item.label()))
}

/// Why putting `entry`'s old value back at `at`, where the desk found its
/// device, may not go for `caller`, when it isn't a person (#3117): the
/// entry's target is in the table's strongest group, or reaches a File the
/// device's BACnet/SC ports name, or any File when they can't be learned.
/// Stops once the caller goes, which sends nothing.
pub(super) async fn revert_for_a_person<T: TransportPort + 'static>(
    client: &BACnetClient<T>,
    rate: &RequestLimits,
    caller: &dyn Caller,
    entry: &Entry,
    at: &DeviceAddress,
) -> Option<String> {
    if caller.person() {
        return None;
    }
    let (object_type, property) = (ObjectType::from_raw(entry.object_type), entry.property());
    let why = match tiers::reach(object_type, property).person_only() {
        Some(why) => why,
        None if certs::reached(object_type, property) => {
            let once = CertFiles::new();
            let known = caller.cert_files().unwrap_or(&once);
            let named = tokio::select! {
                biased;
                () = caller.going() => return Some("the session ended".into()),
                named = known.named(client, rate, at, entry.device) => named,
            };
            let file = entry.object()?;
            certs::judged(file, named.as_deref())?
        }
        None => return None,
    };
    Some(format!("{} is for a person only: {why}", entry.label()))
}

/// Drop what `caller`'s session knows of device `device`'s port
/// references when one of the `touched` targets (object type and property)
/// may change them ([`certs::changes_references`]), whatever came of it.
pub(super) fn references_changed(
    caller: &dyn Caller,
    device: u32,
    touched: impl IntoIterator<Item = (ObjectType, PropertyIdentifier)>,
) {
    let mut touched = touched.into_iter();
    if touched.any(|(object_type, property)| certs::changes_references(object_type, property))
        && let Some(known) = caller.cert_files()
    {
        known.forget(device);
    }
}

/// How `ledger` places a write to the device `device` at `address` among
/// its entries: the client's own network's number, and whether the entries
/// kept without an address for `device` (written before #2560) are the
/// device at `address`. They are only when the discovery table's one claim
/// to the instance is there, where their revert would go too; two claims,
/// or one elsewhere, keep them apart (see [`Ledger::begin`]). Sends
/// nothing.
pub(super) async fn place<T: TransportPort + 'static>(
    client: &BACnetClient<T>,
    ledger: Option<&Ledger>,
    address: &DeviceAddress,
    device: u32,
) -> Place {
    let own = client.network_number();
    let unaddressed = ledger.is_some_and(|l| l.has_unaddressed(device))
        && DeviceAddress::claiming(client, device)
            .await
            .is_ok_and(|at| at.localized(own) == address.clone().localized(own));
    Place { own, unaddressed }
}
