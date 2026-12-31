//! A File a BACnet/SC port of its device may keep a certificate in, judged
//! before a one-shot `file-write` (#3117) or `delete-object` (#3130) reaches
//! it: the device's Network Ports are read ([`judged`]), and a request to a
//! File they name, or to any File when which ones they name couldn't be
//! learned, is for a person only ([`person_only`]). On a profile, whose
//! audit log records it, `commands::write::recorded` takes it from there;
//! without one there is nowhere to record it, so it is refused.

use bacnet_client::client::BACnetClient;
use bacnet_ops::DeviceAddress;
use bacnet_ops::limits::RequestLimits;
use bacnet_tool::class::Class;
use bacnet_tool::safety::{Tier, certs};
use bacnet_transport::port::TransportPort;
use bacnet_types::enums::ObjectType;
use bacnet_types::primitives::ObjectIdentifier;

use crate::core::guard::{Reason, Refusal};

/// A one-shot command that reaches a File outside the write desk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Request {
    /// `file-write`, an AtomicWriteFile.
    FileWrite,
    /// `delete-object`, a DeleteObject.
    DeleteObject,
}

impl Request {
    /// The command's name, on its refusals and audit records.
    pub(crate) fn command(self) -> &'static str {
        match self {
            Self::FileWrite => "file-write",
            Self::DeleteObject => "delete-object",
        }
    }
}

/// Why a request that reaches `object` on the device at `address` is for a
/// person only, by the Files its Network Ports name, read now
/// ([`certs::read`], [`certs::judged`]) from instance `device`, or by the
/// wildcard instance when it isn't known; `None` when it isn't. Nothing is
/// read for an object that isn't a File.
pub(crate) async fn judged<T: TransportPort + 'static>(
    client: &BACnetClient<T>,
    address: &DeviceAddress,
    device: Option<u32>,
    object: ObjectIdentifier,
) -> Option<&'static str> {
    if object.object_type() != ObjectType::FILE {
        return None;
    }
    let rate = RequestLimits::new(0);
    let named = certs::read(client, &rate, address, device).await;
    certs::judged(object, named.as_deref())
}

/// Where a request refused for a person only stood.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Profile {
    /// No `--profile`, so no audit log to record it in.
    None,
    /// On a profile, with stdin not a terminal (which takes `tui`).
    #[cfg(feature = "tui")]
    Piped,
}

/// The refusal of `request` to `file` for a person only, saying `why`
/// ([`judged`]). A File a BACnet/SC port names is refused wherever it was
/// asked for: `sc-cert stage` writes the certificate Files of a BACnet/SC
/// port that names all three (`ScPortFiles::from_rows`), and none is
/// deleted while a port names it. The references are read-only (Addendum
/// 135-2020cc, Clauses 12.56.Y24 to 12.56.Y26), so no write from here
/// changes them. Any other File, on a device whose ports couldn't be read,
/// goes from a person at a terminal on a profile, whose audit log records
/// it first, once the device instance is typed.
pub(crate) fn person_only(
    request: Request,
    file: ObjectIdentifier,
    why: &str,
    profile: Profile,
) -> Refusal {
    let command = request.command();
    let label = bacnet_ops::label::object_label(file);
    let (what, missing) = match (why == certs::CERTIFICATE_FILE, request, profile) {
        (true, Request::FileWrite, _) => (
            format!(
                "is for a person only: {why}. A person stages a port's certificate with `bacnet \
                 sc-cert stage --profile NAME` at a terminal, recorded first; it takes a \
                 BACnet/SC port that names all three certificate Files, and any other port needs \
                 the device's own tool"
            ),
            vec![],
        ),
        (true, Request::DeleteObject, _) => (
            "can't be deleted while a BACnet/SC port of this device names it for a certificate, \
             or its signing request: without the File the port's next validation can fail. A \
             port's references are the device's to set, so its own configuration tool changes or \
             removes the port. To replace a certificate, use `bacnet sc-cert stage`, which \
             takes a BACnet/SC port that names all three certificate Files; any other port needs \
             the device's own tool"
                .to_string(),
            vec![],
        ),
        (false, _, Profile::None) => (
            format!(
                "is for a person only: {why}. A person sends it at a terminal with --profile \
                 NAME, whose audit log records it first, once the device instance is typed"
            ),
            vec!["--profile"],
        ),
        #[cfg(feature = "tui")]
        (false, _, Profile::Piped) => (
            format!(
                "is for a person only: {why}. Run it at a terminal, where it goes once the \
                 device instance is typed"
            ),
            vec![],
        ),
    };
    let message = format!("{command}: {label} {what}; nothing was sent");
    let mut refusal = Refusal::because(
        Reason::PersonOnly,
        command,
        Some(Class::Write),
        missing,
        message,
    );
    refusal.tier = Some(Tier::T3);
    refusal
}
