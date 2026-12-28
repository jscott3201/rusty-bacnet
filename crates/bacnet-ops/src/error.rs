//! [`OpsError`]: why a [`Client`](crate::Client) or
//! [`Device`](crate::Device) call failed as a whole (#2560).
//!
//! The low-level client's errors are sorted by what a caller does next:
//! fix the text it gave ([`OpsError::Parse`]), name the device another way
//! ([`OpsError::UnknownDevice`], [`OpsError::Ambiguous`]), make room in the
//! discovery table ([`OpsError::TableFull`], [`OpsError::NoRoomForRoute`]),
//! try again later ([`OpsError::Unreachable`]), or take the device's answer
//! ([`OpsError::Refused`]). Every other client error passes through as
//! [`OpsError::Client`] unchanged, so the typed errors of `bacnet-types`
//! (#1833) reach the caller as they are. A device that breaks the rules of
//! a paged read is [`OpsError::Paging`]. In a bulk read a property the
//! device refused is its row's [`PropertyError`], and a device that stops
//! answering part way is the [`Readings::stopped`](crate::Readings::stopped)
//! of what was read. A write the client's
//! [`WritePolicy`](crate::WritePolicy) refuses is [`OpsError::Denied`],
//! with nothing sent; a relinquish that went through but whose read after
//! it failed is [`OpsError::ReadBack`]; and an object the device says has
//! no Priority_Array is [`OpsError::NoPriorityArray`]. With `sc-tls`, TLS
//! material a BACnet/SC configuration refused is `OpsError::Tls`, so `?` on
//! `ScNodeTlsConfig::from_pem_files` keeps its typed error (#2600).
//! [`OpsError::written`] says whether a write went through first. A
//! request the limits held back from the requests kept together
//! ([`Device::together`](crate::Device::together)) is
//! [`OpsError::Together`], with nothing sent.

use std::fmt;

use bacnet_types::enums::{ErrorClass, ErrorCode};
use bacnet_types::error::{Error, ErrorDetail, RemoteError};
use bacnet_types::primitives::ObjectIdentifier;

use crate::client::{
    Scope, failed_locally as is_failed_locally, timed_out as is_timed_out,
    unreachable as is_unreachable,
};
use crate::device::{Answer, DeviceAddress};
use crate::format::PropertyError;
use crate::label::kebab;
use crate::limits::TogetherError;
use crate::sc_port::ScPortFault;
use crate::watch::WatchError;
use crate::write::{WriteDenied, Written};

/// Why a high-level call failed as a whole.
///
/// A timeout, a failure of the link and a router's network-layer refusal
/// are all [`Unreachable`]: the device didn't answer, so it may not have
/// seen the request. [`Refused`] is the
/// device's own Error, Reject or Abort PDU, and a request that timed out is
/// never one, even when the low-level client reports the timeout as an
/// abort. Not `Clone`: a link failure holds the operating system's error.
///
/// [`Unreachable`]: Self::Unreachable
/// [`Refused`]: Self::Refused
#[derive(Debug)]
#[non_exhaustive]
pub enum OpsError {
    /// Text or settings this client can't use: a target, an address, an
    /// object or a property that names nothing it can address, a property a
    /// call doesn't read (every property, ALL, is
    /// [`Device::read_object`](crate::Device::read_object)'s), a discovery
    /// scope or range that can't be sent, or MS/TP settings the transport
    /// refuses. Nothing was sent.
    Parse {
        /// What the text was meant to be: `"target"`, `"address"`,
        /// `"object"` or `"property"`; for a discovery's scope or range,
        /// `"network"` or `"range"`; for an MS/TP connect builder's
        /// settings, `"MS/TP settings"`; for a routed path (#2667),
        /// `"routed path"` (a router MAC or network that names none, with
        /// `"address"` and `"network"` from
        /// [`Client::routed_path_at`](crate::Client::routed_path_at)) or
        /// `"routed path limit"` (a limit the client refuses for it).
        what: &'static str,
        /// The text as given.
        input: String,
        /// Why it was refused, as a sentence that names the text.
        reason: String,
    },
    /// No address claims the device named, and none answered a Who-Is for
    /// it; no router is known for a remote station's network; or the
    /// B/IPv6 node at an address didn't say its VMAC. Nothing was sent to
    /// the device.
    UnknownDevice {
        /// The device as it was named: an instance (`1234`, `2:1234`) or an
        /// address (`2:0x05`).
        target: String,
        /// Where the last Who-Is for it went unanswered: the named network,
        /// for a bare instance the client's [`crate::ResolveScope`], and for
        /// a remote address its network (asked after a Who-Is addressed to
        /// the station drew nothing); `None` when none was sent. For
        /// `Some(Scope::Local)`, a bare instance asked on this
        /// network alone (the default), the text says how to reach
        /// further.
        asked: Option<Scope>,
    },
    /// Two or more addresses claim the instance named, so which device is
    /// meant is unknown: none of them confirmed it, asked which device
    /// answers there, or two or more did or said nothing either way
    /// (#2824). So fails a write or command, too, when an address nobody
    /// asked yet claimed the instance during each of its two waits for its
    /// turn at the device (#3268). Nothing but those questions was sent.
    /// Name one of `candidates` by its address instead.
    Ambiguous {
        /// The Device instance named.
        instance: u32,
        /// Every address claiming it, or every one its question left open,
        /// ordered by network and then MAC.
        candidates: Vec<DeviceAddress>,
    },
    /// The device isn't confirmed as the instance at `at`, and nothing but
    /// the question of which device answers there was sent (`answer` says
    /// what it did). Either a handle made from the instance (`placing`)
    /// found it claimed at that one address only, or, while handles follow
    /// it already, at the address they hold, and the device there didn't
    /// confirm it (#2824); or a write (or relinquish) through a handle
    /// following it was refused (#2795), as its table row names another
    /// device at the address the handle holds and, asked, the device there
    /// is silent or another, or no route to it is known, and a write never
    /// goes to another address on its own; or as that device announced
    /// itself as another during each of the write's two waits for its turn
    /// (#3268). A read through a following
    /// handle looks for the device, asking its address first; a write after
    /// it goes where the read moved the handle.
    NotConfirmed {
        /// The instance named.
        instance: u32,
        /// The address asked: the instance's one claim, or the place the
        /// handles following it hold.
        at: DeviceAddress,
        /// For a write (`placing` false): one other address the discovery
        /// table has the instance at, if one, unconfirmed, as the table
        /// takes I-Ams nobody asked for. For a handle's first placement
        /// while handles follow the instance at `at`: the address whose
        /// device did confirm it, where a read through those handles moves
        /// them. `None` for a placement on the instance's one claim.
        candidate: Option<DeviceAddress>,
        /// What the device at `at` did when asked which device it is:
        /// silent, another instance, no such Device object, or the question
        /// turned away; or, not asked, that it announced itself as another
        /// while the write waited ([`Answer::Announced`]). `None` when it
        /// wasn't asked, as no route to it is known.
        answer: Option<Answer>,
        /// A handle's first placement by instance (#2824), rather than a
        /// write through a following handle (#2795).
        placing: bool,
    },
    /// A first placement of `instance` by its instance settled with the
    /// client's discovery table full (4,096 addresses, #2824), and no row
    /// left of those it keeps for answers to a Who-Is for one instance
    /// (#2833): the 1,024 rows are taken, five or more new addresses
    /// answered, the Who-Is went out more than 30 seconds ago or while 256
    /// other instances were looked for, or none was sent. An answer dropped
    /// during the placement counts though rows went since. The device's own
    /// answer may have been dropped unheard, so the claims the table holds
    /// may leave it out. A write or command through handles whose place is
    /// contested fails so as well, when it asks again, or when such an
    /// answer was dropped as it waited for its turn at the device a second
    /// time (#3268). Nothing but the Who-Is, and then the questions which
    /// device answers, was sent. Name the device by
    /// its address, or make room in the table. An address behind a router
    /// serves only while the table holds a row for it, which names the
    /// router: with none, the station is looked for by a Who-Is that names
    /// no instance, whose answer finds no room either
    /// ([`NoRoomForRoute`](Self::NoRoomForRoute)).
    TableFull {
        /// The Device instance named.
        instance: u32,
    },
    /// No route to the station at a remote `address`, for want of room in
    /// the client's discovery table (4,096 addresses, #3248): only the
    /// station's row there names its router, and the table has none for it.
    /// Either a lookup by the address got no answer the client kept, and the
    /// table dropped an I-Am meanwhile, the station's own or another's, so
    /// the station may be there or silent; or a request through a handle
    /// pinned to the address found its row gone and the table full; or one
    /// through a handle following an instance looked for its device there
    /// again, and the rows kept for its answer were taken too. Nothing of
    /// the request that failed so was sent but a lookup's Who-Is. Requests
    /// before it in the same call may have gone: this can end a read part
    /// way, or be the source of a [`ReadBack`](Self::ReadBack) or a
    /// [`ScPortFault::VerdictUnread`], whose write went through. Make room
    /// in the table, or name the router too, in a request of the low-level
    /// client's ([`Station::routed`](crate::Station::routed)). A Who-Is
    /// that couldn't be sent is not this error, but the link's own.
    NoRoomForRoute {
        /// The station's address.
        address: DeviceAddress,
    },
    /// The device, or the way to it, didn't answer: the request timed out
    /// (the client's own timeout, or the transaction state machine giving
    /// up on its retries), the link failed, or a router on the way refused
    /// it, its Reject-Message-To-Network ending it ([`Error::NetworkRejected`],
    /// #2724), whose text names the router, the network and the reason.
    Unreachable {
        /// Where the request went.
        device: DeviceAddress,
        /// The low-level client's error.
        source: Error,
    },
    /// The device answered with an Error, Reject or Abort PDU.
    Refused {
        /// Where the request went.
        device: DeviceAddress,
        /// The device's answer: an Error PDU's class and code, or a Reject
        /// or Abort PDU's reason.
        error: RemoteError,
        /// The fields an Error PDU's production adds after the class and
        /// code, as the client decoded them (`Error::Structured`); `None`
        /// for an answer without them.
        detail: Option<Box<ErrorDetail>>,
    },
    /// The device broke a rule of a paged read, so reading on would repeat
    /// what was read or never end. What was read stays unreported: the
    /// call fails.
    Paging(PagingFault),
    /// A watch couldn't be made or changed ([`WatchError`] says why: its hub
    /// watches as many points as it may, its settings are refused, every
    /// range of subscriber process identifiers is held, or it has ended).
    /// Nothing was watched or changed.
    Watch(WatchError),
    /// TLS material a BACnet/SC configuration refused, as its constructor
    /// reported it: a file that can't be read, PEM that doesn't decode, a
    /// key that isn't the chain leaf's, and the like;
    /// [`ScTlsConfigError::input`](crate::ScTlsConfigError::input) names
    /// the file at fault. Nothing was sent. With `sc-tls`.
    #[cfg(feature = "sc-tls")]
    #[cfg_attr(docsrs, doc(cfg(feature = "sc-tls")))]
    Tls(crate::ScTlsConfigError),
    /// Any other failure the low-level client reported, as it reported it:
    /// an answer that doesn't decode, a request too long for the path, and
    /// the like.
    Client(Error),
    /// The client's [`WritePolicy`](crate::WritePolicy) refuses the
    /// priority a write or relinquish named. Nothing was sent.
    Denied(WriteDenied),
    /// A relinquish the device acknowledged, so it took effect, whose read
    /// of the object's priorities after it failed. Don't send it again:
    /// read them once the device answers
    /// ([`Device::priority_array`](crate::Device::priority_array)).
    ReadBack {
        /// The relinquish, as sent.
        written: Box<Written>,
        /// Why the read after it failed.
        source: Box<OpsError>,
    },
    /// The device says the object has no Priority_Array (an unknown
    /// property), so its Present_Value isn't commandable: a value object
    /// built without one, say. For a relinquish, the device took the NULL
    /// first as a write to a property that isn't commandable, which
    /// changes nothing (Clause 19.2.1), and `relinquished` holds it.
    NoPriorityArray {
        /// Where the read went.
        device: DeviceAddress,
        /// The object.
        object: ObjectIdentifier,
        /// The relinquish acknowledged before the read, if one was.
        relinquished: Option<Box<Written>>,
    },
    /// An Object_List the device couldn't send whole was read element by
    /// element, and one element's read failed: part of a list is not the
    /// device, so the call that needed the list fails
    /// ([`Device::inventory`](crate::Device::inventory)).
    ObjectList {
        /// The element whose read failed, from 1.
        index: u32,
        /// How many elements the list said it has.
        total: u32,
        /// Why that element's read failed.
        source: Box<OpsError>,
    },
    /// A step on a BACnet/SC port's certificates failed other than by the
    /// device's refusal or silence ([`crate::sc_port`]): the object is not
    /// such a port, the input is not a certificate, or a step after an
    /// acknowledged one failed, which the fault says (#2852).
    ScPort(ScPortFault),
    /// A request inside [`Device::together`](crate::Device::together) that
    /// wasn't sent, which the [`TogetherError`] says why: the longest time
    /// the device may be held is over, or the request was for another
    /// device, which other requests kept together hold. Nothing of it was
    /// sent, for a write too, and the device isn't at fault: it is
    /// [`failed_locally`](Self::failed_locally), never
    /// [`unreachable`](Self::unreachable). It speaks of the one request that
    /// was refused: in a call that sends several, an earlier one may have
    /// gone. A write that went, whose read after it was refused so, is
    /// [`ReadBack`](Self::ReadBack), with this as its source.
    Together(TogetherError),
}

impl OpsError {
    /// The text of an [`OpsError::NotConfirmed`], each address as `show`
    /// writes it (a front end's link form, say); `None` for another error.
    /// The advice differs for a first placement and a write.
    pub fn not_confirmed_text(&self, show: &dyn Fn(&DeviceAddress) -> String) -> Option<String> {
        let Self::NotConfirmed {
            instance,
            at,
            candidate,
            answer,
            placing,
        } = self
        else {
            return None;
        };
        let (at, said) = (show(at), said(*answer));
        Some(match (placing, candidate) {
            // Handles follow the instance at `at` already, and the device
            // at the candidate confirmed it: a new handle never moves them.
            (true, Some(candidate)) => format!(
                "device {instance} isn't confirmed at {at}, where the handles already following \
                 it are: asked which device answers there, {said}. The device at {} confirmed \
                 it, but a new handle never moves the handles following the instance: read \
                 through them (a read asks their address first and moves them), or drop them, \
                 then make the handle again",
                show(candidate)
            ),
            (true, None) => format!(
                "device {instance} isn't confirmed at {at}: asked which device answers there, \
                 {said}, and nothing is sent to an address its device hasn't confirmed: make \
                 the handle again once the device answers, after a discovery if it moved"
            ),
            (false, candidate) => {
                let when = match answer {
                    Some(Answer::Announced(_)) => "while the write waited for its turn",
                    _ => "asked which device answers there",
                };
                let mut text = format!(
                    "device {instance} isn't confirmed at {at}, where the handle reaches it: \
                     {when}, {said}, and a write never goes elsewhere on its own"
                );
                if let Some(candidate) = candidate {
                    text.push_str(&format!(
                        "; the discovery table has it at {}",
                        show(candidate)
                    ));
                }
                text.push_str(": read through the handle first, which looks for the device");
                text
            }
        })
    }

    /// The low-level client's `error` for a request to `device`.
    pub(crate) fn at(device: &DeviceAddress, error: Error) -> Self {
        if is_unreachable(&error) {
            return Self::Unreachable {
                device: device.clone(),
                source: error,
            };
        }
        let (error, detail) = match error {
            Error::Remote(remote) => (remote, None),
            Error::Structured {
                class,
                code,
                detail,
            } => (RemoteError::Error { class, code }, Some(detail)),
            error => return Self::from(error),
        };
        Self::Refused {
            device: device.clone(),
            error,
            detail,
        }
    }

    /// Text refused as a `what`, for `reason`.
    pub(crate) fn parse(what: &'static str, input: &str, reason: String) -> Self {
        Self::Parse {
            what,
            input: input.to_string(),
            reason,
        }
    }

    /// True when the device, or the way to it, isn't answering: a timeout,
    /// a link failure or a router's network reject. Reading on would only
    /// fail the same way. Also
    /// true for a [`Client`](Self::Client) error of that kind, which a
    /// conversion that names no device ([`From<Error>`]) leaves there. False
    /// for a [`ReadBack`](Self::ReadBack), whose write went through.
    pub fn unreachable(&self) -> bool {
        match self {
            Self::Unreachable { .. } => true,
            Self::Client(error) => is_unreachable(error),
            Self::ObjectList { source, .. } => source.unreachable(),
            Self::ScPort(fault) => fault.source().is_some_and(Self::unreachable),
            _ => false,
        }
    }

    /// True when the client or its own link failed the request on this
    /// side, with no word from the device (#1833): a transport that isn't
    /// started or has stopped, a client that stopped, and the client's
    /// other refusals ([`failed_locally`](crate::raw::failed_locally) lists
    /// them). The next request fails the same way, so a caller reading
    /// several properties stops on it, as on [`unreachable`](Self::unreachable),
    /// rather than taking it as one property's answer. It is never also
    /// unreachable: a stopped local link is not a device that stopped
    /// answering.
    pub fn failed_locally(&self) -> bool {
        match self {
            Self::Together(_) => true,
            Self::Client(error) => is_failed_locally(error),
            Self::ObjectList { source, .. } => source.failed_locally(),
            Self::ScPort(fault) => fault.source().is_some_and(Self::failed_locally),
            _ => false,
        }
    }

    /// True when the request timed out; a link failure is unreachable but
    /// not a timeout.
    pub fn timed_out(&self) -> bool {
        match self {
            Self::Unreachable { source: error, .. } | Self::Client(error) => is_timed_out(error),
            Self::ObjectList { source, .. } => source.timed_out(),
            Self::ScPort(fault) => fault.source().is_some_and(Self::timed_out),
            _ => false,
        }
    }

    /// The device's Error, Reject or Abort, when it answered with one.
    pub fn remote(&self) -> Option<RemoteError> {
        match self {
            Self::Refused { error, .. } => Some(*error),
            Self::Client(error) => error.remote(),
            Self::ObjectList { source, .. } => source.remote(),
            Self::ScPort(fault) => fault.source().and_then(Self::remote),
            Self::NoPriorityArray { .. } => Some(RemoteError::Error {
                class: ErrorClass::PROPERTY,
                code: ErrorCode::UNKNOWN_PROPERTY,
            }),
            _ => None,
        }
    }

    /// The write the device acknowledged before the call failed, when one
    /// was: it took effect, so it needs no second send. A
    /// [`ReadBack`](Self::ReadBack)'s relinquish, whose view of the slots
    /// after isn't known, and a [`NoPriorityArray`](Self::NoPriorityArray)
    /// relinquish, which changed nothing.
    pub fn written(&self) -> Option<&Written> {
        match self {
            Self::ReadBack { written, .. } => Some(written),
            Self::NoPriorityArray { relinquished, .. } => relinquished.as_deref(),
            _ => None,
        }
    }
}

impl From<Error> for OpsError {
    /// A client error that names no device a request went to: the device
    /// lookups' errors as [`UnknownDevice`](Self::UnknownDevice) and
    /// [`Ambiguous`](Self::Ambiguous), [`Error::Together`] as
    /// [`Together`](Self::Together), anything else as
    /// [`Client`](Self::Client). The [`Device`](crate::Device) methods sort
    /// a request's error by its device instead.
    fn from(error: Error) -> Self {
        match error {
            Error::UnknownDevice { device } => Self::UnknownDevice {
                target: device,
                asked: None,
            },
            Error::AmbiguousDevice {
                instance,
                candidates,
            } => Self::Ambiguous {
                instance,
                candidates: candidates
                    .iter()
                    .filter_map(|c| DeviceAddress::new(c.network_number, &c.mac_address).ok())
                    .collect(),
            },
            Error::Together(held) => Self::Together(held),
            error => Self::Client(error),
        }
    }
}

impl From<OpsError> for PropertyError {
    /// A call's error as one property's: the device's answer as
    /// [`PropertyError::Remote`], anything else as its text. For a front
    /// end that reads one property among others and keeps the rest when it
    /// fails, as a bulk read does.
    fn from(error: OpsError) -> Self {
        match error.remote() {
            Some(remote) => Self::Remote(remote),
            None => Self::Other(error.to_string()),
        }
    }
}

impl fmt::Display for OpsError {
    /// The same text the low-level client's error would show, so a front
    /// end's messages read as before: a refused text by its reason, a
    /// device's answer as the client writes it (a structured error's
    /// detail included), the lookups' errors as `Error::UnknownDevice` and
    /// `Error::AmbiguousDevice` write theirs, and a broken paging rule as
    /// [`PagingFault`] writes it.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Parse { reason, .. } => f.write_str(reason),
            Self::UnknownDevice {
                target,
                asked: None,
            } => {
                write!(
                    f,
                    "device {target} is not known to the client; discover it first"
                )
            }
            Self::UnknownDevice {
                target,
                asked: Some(Scope::Local),
            } => write!(
                f,
                "device {target} did not answer a Who-Is on this network, the only one \
                 asked: name its network in the target (5:{target} for network 5), or widen \
                 the client's resolve scope (with_resolve_scope)"
            ),
            Self::UnknownDevice {
                target,
                asked: Some(Scope::Network(network)),
            } => write!(
                f,
                "device {target} did not answer a Who-Is on network {network}"
            ),
            Self::UnknownDevice {
                target,
                asked: Some(Scope::Global),
            } => write!(f, "device {target} did not answer a Who-Is on any network"),
            Self::UnknownDevice {
                target,
                asked: Some(Scope::Directed(_)),
            } => write!(
                f,
                "device {target} did not answer a station-directed Who-Is"
            ),
            Self::Ambiguous {
                instance,
                candidates,
            } => {
                write!(
                    f,
                    "device {instance} is claimed by {} addresses: ",
                    candidates.len()
                )?;
                for (i, address) in candidates.iter().enumerate() {
                    if i > 0 {
                        f.write_str(", ")?;
                    }
                    write!(f, "{address}")?;
                }
                f.write_str("; name one by its address")
            }
            Self::NotConfirmed { .. } => {
                let text = self.not_confirmed_text(&|address| address.to_string());
                f.write_str(&text.unwrap_or_default())
            }
            Self::TableFull { instance } => write!(
                f,
                "device {instance} isn't placed: the discovery table is full, or was during \
                 the lookup (4,096 addresses, and no room left for its answers), so the device's \
                 own answer to the Who-Is for it may have been dropped unheard; nothing more \
                 was sent: name the device by its address (one behind a router serves only \
                 while the table holds it)"
            ),
            Self::NoRoomForRoute { address } => write!(
                f,
                "no route to {address}: the discovery table is full, or was while the station \
                 was looked for (4,096 addresses), so an I-Am from it may have been dropped, \
                 and only its row there says which router serves it"
            ),
            Self::Unreachable { source, .. } => write!(f, "{source}"),
            Self::Refused {
                error,
                detail: None,
                ..
            } => write!(f, "{error}"),
            Self::Refused {
                error,
                detail: Some(detail),
                ..
            } => write!(f, "{error}, {detail}"),
            Self::Paging(fault) => write!(f, "{fault}"),
            Self::ObjectList {
                index,
                total,
                source,
            } => write!(f, "Object_List element {index} of {total}: {source}"),
            Self::Watch(error) => write!(f, "{error}"),
            Self::ScPort(fault) => write!(f, "{fault}"),
            Self::Together(error) => write!(f, "{error}"),
            #[cfg(feature = "sc-tls")]
            Self::Tls(error) => write!(f, "{error}"),
            Self::Client(error) => write!(f, "{error}"),
            Self::Denied(denied) => write!(f, "{denied}"),
            Self::ReadBack { written, source } => {
                let priority = written
                    .priority
                    .map(|p| format!(" at priority {p}"))
                    .unwrap_or_default();
                write!(
                    f,
                    "the device acknowledged the relinquish of {} {}{priority}, \
                     but reading its priorities back failed: {source}",
                    crate::label::object_label(written.property.object),
                    kebab(written.property.property),
                )
            }
            Self::NoPriorityArray {
                device,
                object,
                relinquished,
            } => {
                write!(
                    f,
                    "{} at {device} has no Priority_Array, the device says, so its \
                     present-value isn't commandable",
                    crate::label::object_label(*object)
                )?;
                match relinquished.as_ref().and_then(|w| w.priority) {
                    Some(p) => write!(
                        f,
                        "; the NULL sent at priority {p} was acknowledged and changed nothing"
                    ),
                    None => Ok(()),
                }
            }
        }
    }
}

impl std::error::Error for OpsError {
    /// The low-level (or TLS configuration) error's own source, not that
    /// error: the text above is already its text, so a front end that prints
    /// the chain shows each cause once. Match `OpsError::Tls` (with
    /// `sc-tls`) for the typed TLS error itself.
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Unreachable { source: error, .. } | Self::Client(error) => error.source(),
            #[cfg(feature = "sc-tls")]
            Self::Tls(error) => error.source(),
            Self::ReadBack { source, .. } | Self::ObjectList { source, .. } => source.source(),
            _ => None,
        }
    }
}

#[cfg(feature = "sc-tls")]
impl From<crate::ScTlsConfigError> for OpsError {
    /// As [`OpsError::Tls`], so `?` on an SC TLS constructor reaches an
    /// `OpsError` with its typed error.
    fn from(error: crate::ScTlsConfigError) -> Self {
        Self::Tls(error)
    }
}

impl From<TogetherError> for OpsError {
    fn from(error: TogetherError) -> Self {
        Self::Together(error)
    }
}

impl From<WriteDenied> for OpsError {
    fn from(denied: WriteDenied) -> Self {
        Self::Denied(denied)
    }
}

pub use bacnet_ops_core::error::{PagingFault, ParseError};

impl From<ParseError> for OpsError {
    /// [`OpsError::Parse`], with the same parts and so the same text.
    fn from(error: ParseError) -> Self {
        Self::Parse {
            what: error.what,
            input: error.input,
            reason: error.reason,
        }
    }
}

impl From<PagingFault> for OpsError {
    fn from(fault: PagingFault) -> Self {
        Self::Paging(fault)
    }
}

/// What `answer`, the device's to the question of which device it is,
/// says, for an error's text; `None` when it wasn't asked.
pub(crate) fn said(answer: Option<Answer>) -> String {
    match answer {
        Some(Answer::Is(found) | Answer::Has(found)) => format!("it answered as device {found}"),
        Some(Answer::Not) => "it has no such Device object".into(),
        Some(Answer::Unclear) => "it turned the question away".into(),
        Some(Answer::Failed | Answer::Together(_)) => "the question couldn't be sent".into(),
        Some(Answer::Silent) => "it didn't answer".into(),
        Some(Answer::Announced(found)) => format!("it announced itself as device {found}"),
        None => "no route to it is known".into(),
    }
}

#[cfg(test)]
#[path = "error_tests.rs"]
mod tests;
