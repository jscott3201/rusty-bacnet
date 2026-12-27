//! Who gives a client its network's number (#3157): the client's own
//! questions, the application's calls, or the application itself.
use super::*;
use bacnet_types::network_number::NetworkNumber;

/// Who gives the client the number of the network it is on
/// ([`ClientOptions::with_network_number`]).
///
/// The client uses the number to know that an address naming its own
/// network is a station on its own link. By default it asks for it, with a
/// What-Is-Network-Number (Clause 6.4.19), when something first needs it.
/// An application that must account for what its calls send, or that may
/// send only what an operator approved, takes [`Self::AskOnCall`] or
/// [`Self::Given`]: neither ever sends the question by itself, so a Who-Is
/// is one frame.
///
/// # While the number is unknown
///
/// Every request goes out as addressed. What is lost is the discovery
/// table's match of a routed address on this network with the station's own
/// row: when a router relays back the I-Am of a device on this link, the
/// row it makes, which names this network by its number, is not matched
/// with the same station's local row. The device then has two addresses in
/// the table, and a request by its instance is refused as ambiguous
/// ([`Error::AmbiguousDevice`]) while both rows are there. With
/// [`Self::AskOnCall`] that lasts until
/// [`BACnetClient::what_is_network_number`] is called and answered, at
/// which point the rows are matched.
///
/// # What the client's own tasks still send
///
/// The setting is about the question alone. These frames go out from the
/// client's own tasks whatever it says, and make no
/// [request record](outcome):
///
/// - one Who-Is-Router-To-Network, after the answers to a question agreed
///   on a number the client did not hold, to check that no router on the
///   link routes to it. With [`Self::AskOnCall`] only a call to
///   [`BACnetClient::what_is_network_number`] can lead to one, and with
///   [`Self::Given`] none is sent;
/// - the checks of a routed path (#2823), when a device's I-Am comes
///   through another router than the one its row names: a Who-Is to one
///   device through the old router and, if nothing comes back, one router
///   query for its network;
/// - the answers to what other stations send: a Network-Number-Is to a
///   device that asks while the number is known, and the acknowledgments,
///   rejects and aborts that a request or an answer calls for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum NetworkNumberSource {
    /// The client asks when something needs the number and it is unknown:
    /// before its first Who-Is, and when it first stores a routed device.
    /// After a question went, it asks again each time the link comes back
    /// while the number is still unknown. An announcement nobody asked for
    /// that names another number than the one held has it ask too, at most
    /// once a minute.
    #[default]
    AskAsNeeded,
    /// The client asks only when the application calls
    /// [`BACnetClient::what_is_network_number`], and learns the number from
    /// the answers to that call as [`Self::AskAsNeeded`] does. A link that
    /// comes back after such a call does not repeat it.
    ///
    /// An announcement nobody asked for has the client send nothing and
    /// changes nothing. It still comes through
    /// [`BACnetClient::network_reports`], so an application that hears one
    /// can call [`BACnetClient::what_is_network_number`] itself.
    ///
    /// **On a node** (`Node::client_with` of `bacnet-endpoint`) this stops
    /// the client's own questions only. The node has one owner of the
    /// number, for its server as for its client, and that owner still asks
    /// when an announcement names another number than the one it holds,
    /// unless the node's registered Network Port has a configured number.
    /// Configuring that number is how an application on a node keeps the
    /// question off the link altogether.
    AskOnCall,
    /// The application's own number, 1 to 65534. The client holds it as a
    /// configured one from before its first send: it never asks by itself,
    /// a number heard from the link does not replace it (Clause 6.4.20),
    /// and another device that asks is answered with it, flagged as
    /// configured, on a link that takes the network number controls.
    /// [`BACnetClient::what_is_network_number`] still asks, and its answers
    /// come through [`BACnetClient::network_reports`] alone.
    ///
    /// **Give the link's real number.** The client sends every request to a
    /// station on the given network to its own link, with no destination
    /// network in it. With a wrong number the real network of that number is
    /// out of reach: the requests to its devices go to the local link
    /// instead, where a station with the same MAC may answer them. Nothing
    /// heard corrects that. An announcement of another number, flagged as
    /// configured, is logged at debug level, at most once every ten
    /// seconds, and [`BACnetClient::network_reports`] shows each number the
    /// link announces, so an application can compare.
    ///
    /// Refused at start with [`Error::InvalidConfig`]: a number outside
    /// 1..=65534; on a node's seat, where the node's registered Network
    /// Port holds the number; and on a router's application port, which is
    /// on every one of the router's networks and has no one number.
    Given(u16),
}

impl NetworkNumberSource {
    /// Whether the client may ask with no call from the application.
    pub(super) fn asks_by_itself(self) -> bool {
        self == Self::AskAsNeeded
    }

    /// The number the client holds as it starts: the application's, as a
    /// configured one, or unknown.
    pub(super) fn held(self) -> NetworkNumber {
        match self {
            // `validate` refused the one number this has no state for.
            Self::Given(number) => NetworkNumber::configured(number).unwrap_or_default(),
            Self::AskAsNeeded | Self::AskOnCall => NetworkNumber::default(),
        }
    }

    /// Refuse a given number that no network can have: 0 and 65535 are
    /// reserved.
    pub(super) fn validate(self) -> Result<(), Error> {
        match self {
            Self::Given(number @ (0 | u16::MAX)) => {
                let label = "invalid network number {}; expected 1..=65534";
                let refusal = Refusal::new(label).with_value(u64::from(number));
                Err(Error::InvalidConfig(refusal))
            }
            _ => Ok(()),
        }
    }

    /// Refuse a given number on a router's application port, which is on
    /// each of the `attached` networks: as this client's own, one of them
    /// would have its requests go out with no DNET, which the port refuses.
    pub(super) fn fits_port(self, attached: &[u16]) -> Result<(), Error> {
        match self {
            Self::Given(_) if !attached.is_empty() => Err(Error::InvalidConfig(Refusal::new(
                "a network number can't be given to a client on a router's application port: \
                     the port is on every one of the router's networks, so no one number is its \
                     own",
            ))),
            _ => Ok(()),
        }
    }

    /// Refuse a given number on a node's seat: the node's number is its
    /// registered Network Port's, and the client shares it.
    pub(super) fn fits_seat(self) -> Result<(), Error> {
        match self {
            Self::Given(_) => Err(Error::InvalidConfig(Refusal::new(
                "a network number can't be given to a client on a node's seat: the node's number \
                 is its registered Network Port's; configure it there",
            ))),
            _ => Ok(()),
        }
    }
}

impl ClientOptions {
    /// Who gives the client its network's number: its own questions when
    /// something needs it (the default), the application's calls alone, or
    /// the application itself ([`NetworkNumberSource`]).
    pub fn with_network_number(mut self, source: NetworkNumberSource) -> Self {
        self.network_number = source;
        self
    }
}
