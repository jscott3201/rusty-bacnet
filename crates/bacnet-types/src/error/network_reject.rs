//! [`NetworkReject`]: a router's refusal of a confirmed request (#2724).

use core::fmt;

use bacnet_npdu::{Mac, RejectMessageReason};

use crate::data_link::DataLink;
use crate::enums::ErrorCode;
use crate::mac_text::{MacText, StationText};

/// A router's reject (Reject-Message-To-Network) of a confirmed request: a
/// router on the way would not pass it on toward the station's network
/// (Clause 6.4.4).
///
/// The client takes a reject as a request's own only when the router the
/// request went to delivered it to this station alone, naming the request's
/// network, after the request was on its way;
/// [`Error::NetworkRejected`](super::Error::NetworkRejected) says which
/// reasons end a request at once, and
/// [`Error::RouterBusyTimeout`](super::Error::RouterBusyTimeout) carries a
/// busy reject (reason 2) the request then timed out after.
///
/// It displays the router in its link's own address form (`10.0.0.1:47808`
/// on BACnet/IP, `mstp:5`, `bip6:0x0004D2`, colon-separated hex on
/// BACnet/SC; `0x` and hex on a link the transport doesn't name, since no
/// MAC length says which host it is), the router farther along that sent
/// it when it came through
/// this one, the network, the reason by name in lower case with hyphens
/// beside its number, and whether the device can have received the request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct NetworkReject {
    /// The router's MAC on the client's link: the link peer the reject came
    /// from, which is the router the request was sent through.
    pub router: Mac,
    /// The client's data link, which says how to write [`router`](Self::router);
    /// `None` when the transport doesn't say.
    pub link: Option<DataLink>,
    /// The network the reject names, the request's DNET.
    pub network: u16,
    /// Why the router refused it. The set is open: an octet the standard
    /// doesn't name is kept as received.
    pub reason: RejectMessageReason,
    /// The router that sent the reject, when it came through
    /// [`router`](Self::router) from farther along: the network and MAC its
    /// NPDU named as its source. `None` when `router` sent it itself.
    pub refused_by: Option<(u16, Mac)>,
    /// Whether the reject was for the one frame the request had sent, so
    /// the device never received the request. `false` after a retry or a
    /// segment: an earlier one may have reached the device. `false` also
    /// after one frame while the reject may have been for an earlier
    /// request to the same network through the same router (#3240), or for
    /// another frame the client sent there, such as the acknowledgment of a
    /// notification, an unconfirmed request or a Segment-ACK (#3244): a
    /// reject names no request, so one for any of them can end this one.
    /// Then the device may have received the request, and a write may have
    /// taken effect.
    ///
    /// A client that takes confirmed notifications, of COV or of events,
    /// from behind that router acknowledges them all the time, so nearly
    /// every request refused there is `false`. That is no fault: the reject
    /// may have been for an acknowledgment. A watch of `bacnet-ops` doesn't
    /// cause it, however many points it has: it subscribes for unconfirmed
    /// notifications, which nobody acknowledges.
    ///
    /// It is always `false` for a client on a node with a server: the server
    /// sends its replies and notifications over the same link, where the
    /// client can't see them, and the reject may have been for one.
    pub single_frame: bool,
}

impl NetworkReject {
    /// The reject the router at `router` on `link` sent for `network`,
    /// from that router itself. The device may have received the request
    /// ([`Self::after_one_frame`] says otherwise).
    pub const fn new(
        router: Mac,
        link: Option<DataLink>,
        network: u16,
        reason: RejectMessageReason,
    ) -> Self {
        Self {
            router,
            link,
            network,
            reason,
            refused_by: None,
            single_frame: false,
        }
    }

    /// This reject, sent by the router at `mac` on `network` and relayed
    /// through [`router`](Self::router).
    #[must_use]
    pub const fn relayed_from(mut self, network: u16, mac: Mac) -> Self {
        self.refused_by = Some((network, mac));
        self
    }

    /// This reject, for the one frame the request sent, and for no other
    /// frame of the client's: the device never received it.
    #[must_use]
    pub const fn after_one_frame(mut self) -> Self {
        self.single_frame = true;
        self
    }

    /// The router in its link's own address form, as [`NetworkReject`]
    /// displays it and the tools' address arguments read it back; `0x` and
    /// hex when [`link`](Self::link) is `None` or the loopback
    /// ([`MacText::new`]).
    pub fn router(&self) -> impl fmt::Display + '_ {
        MacText::new(self.link, self.router.as_slice())
    }

    /// The router farther along that sent the reject, as `5:0x0A` (its
    /// network and MAC), when it came through [`router`](Self::router).
    pub fn refused_by(&self) -> Option<impl fmt::Display + '_> {
        self.refused_by
            .as_ref()
            .map(|(network, mac)| StationText::new(*network, mac.as_slice()))
    }

    /// What the reject says, without whether the device can have received
    /// the request: the routers, the network and the reason.
    pub fn what(&self) -> impl fmt::Display + '_ {
        What(self)
    }

    /// The COMMUNICATION error code Clause 18 gives a network request that
    /// failed this way: NOT_ROUTER_TO_DNET for reason 1, ROUTER_BUSY for 2,
    /// UNKNOWN_NETWORK_MESSAGE for 3, MESSAGE_TOO_LONG for 4,
    /// SECURITY_ERROR for 5 (a reason earlier revisions defined) and
    /// ADDRESSING_ERROR for 6; OTHER for any other reason. An audit record
    /// of the request carries it as its Result.
    pub const fn error_code(&self) -> ErrorCode {
        match self.reason.to_raw() {
            1 => ErrorCode::NOT_ROUTER_TO_DNET,
            2 => ErrorCode::ROUTER_BUSY,
            3 => ErrorCode::UNKNOWN_NETWORK_MESSAGE,
            4 => ErrorCode::MESSAGE_TOO_LONG,
            5 => ErrorCode::SECURITY_ERROR,
            6 => ErrorCode::ADDRESSING_ERROR,
            _ => ErrorCode::OTHER,
        }
    }
}

impl fmt::Display for NetworkReject {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}; ", self.what())?;
        f.write_str(if self.single_frame {
            "the request never reached the device"
        } else {
            "the request may have reached the device"
        })
    }
}

/// [`NetworkReject::what`].
struct What<'a>(&'a NetworkReject);

impl fmt::Display for What<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let reject = self.0;
        let network = reject.network;
        match reject.refused_by() {
            Some(by) => write!(
                f,
                "Reject-Message-To-Network through router {}, from {by}: ",
                reject.router()
            )?,
            None => write!(
                f,
                "Reject-Message-To-Network from router {}: ",
                reject.router()
            )?,
        }
        match reject.reason {
            RejectMessageReason::NOT_DIRECTLY_CONNECTED => {
                write!(f, "no route to network {network}")
            }
            RejectMessageReason::ROUTER_BUSY => write!(f, "busy for network {network}"),
            RejectMessageReason::UNKNOWN_MESSAGE_TYPE => {
                write!(
                    f,
                    "a network message type it does not know (network {network})"
                )
            }
            RejectMessageReason::MESSAGE_TOO_LONG => {
                write!(f, "the message is too long for network {network}")
            }
            RejectMessageReason::ADDRESSING_ERROR => {
                write!(
                    f,
                    "an address length it found invalid, for network {network}"
                )
            }
            reason if reason.to_raw() == 5 => {
                write!(f, "a security refusal for network {network}")
            }
            _ => write!(f, "the message for network {network} was refused"),
        }?;
        f.write_str(" (")?;
        if let Some(name) = reject.reason.name() {
            super::remote::write_name(f, Some(name), "reason", 0)?;
            f.write_str(", ")?;
        }
        write!(f, "reason {})", reject.reason.to_raw())
    }
}
