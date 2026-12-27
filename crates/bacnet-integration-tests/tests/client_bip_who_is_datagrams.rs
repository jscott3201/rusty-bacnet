//! How many datagrams a Who-Is is on BACnet/IP, by who gives the client its
//! network's number (#3157): with the asking left to the application, or
//! the number given, exactly one; by default the first Who-Is goes after
//! the client's question.
//!
//! The client is a foreign device of a BBMD the test plays on a socket of
//! its own, so each broadcast it makes is one datagram to that socket
//! (Annex J.5) and the test needs neither a physical broadcast nor a shared
//! port: it runs on every platform. A unicast to the same socket, sent
//! last, marks the end; two datagrams from one loopback socket to another
//! arrive in the order they went. The client's frame tap says that nothing
//! went anywhere else.

use std::net::{Ipv4Addr, SocketAddr};

use bacnet_client::client::{
    BACnetClient, Broadcast, ClientConfig, ClientOptions, NetworkNumberSource,
};
use bacnet_encoding::apdu::{Apdu, decode_apdu};
use bacnet_encoding::npdu::decode_npdu;
use bacnet_npdu::NetworkMessageType;
use bacnet_test_support::{bounded, wait_until};
use bacnet_transport::bip::{BipTransport, ForeignDeviceConfig, ForeignRegistrationOutcome};
use bacnet_transport::bvll::{BvlcFunction, decode_bip_mac, decode_bvll, encode_bip_mac};
use bacnet_transport::tap::{FrameTapReceiver, TapDirection};
use bacnet_types::enums::UnconfirmedServiceChoice;
use bytes::Bytes;
use tokio::net::UdpSocket;

const REGISTER: BvlcFunction = BvlcFunction::REGISTER_FOREIGN_DEVICE;
const BROADCAST: BvlcFunction = BvlcFunction::DISTRIBUTE_BROADCAST_TO_NETWORK;
/// The service that marks the end: nothing here sends it but the test.
const MARK: UnconfirmedServiceChoice = UnconfirmedServiceChoice::UNCONFIRMED_PRIVATE_TRANSFER;

/// What a datagram asks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Sent {
    Network(NetworkMessageType),
    Service(UnconfirmedServiceChoice),
}

const QUESTION: Sent = Sent::Network(NetworkMessageType::WHAT_IS_NETWORK_NUMBER);
const WHO_IS: Sent = Sent::Service(UnconfirmedServiceChoice::WHO_IS);

/// The BVLC function and the content of one datagram; no content for a
/// registration, which is the data link's own.
fn read(datagram: &[u8]) -> (BvlcFunction, Option<Sent>) {
    let frame = decode_bvll(datagram).unwrap();
    if frame.function == REGISTER {
        return (REGISTER, None);
    }
    let npdu = decode_npdu(frame.npdu().expect("an NPDU")).unwrap();
    let sent = match npdu.message_type {
        Some(message) => Sent::Network(message),
        None => match decode_apdu(npdu.payload).unwrap() {
            Apdu::UnconfirmedRequest(request) => Sent::Service(request.service_choice),
            other => panic!("neither a question nor an unconfirmed request: {other:?}"),
        },
    };
    (frame.function, Some(sent))
}

/// The BBMD's side: a socket that accepts registrations.
struct Bbmd(UdpSocket);

impl Bbmd {
    /// The next datagram that is not a registration. Those are answered.
    async fn next(&self) -> (BvlcFunction, Sent) {
        loop {
            let (datagram, from) = self.receive().await;
            match read(&datagram) {
                (_, None) => self.accept(from).await,
                (function, Some(sent)) => return (function, sent),
            }
        }
    }

    async fn receive(&self) -> (Bytes, SocketAddr) {
        let mut buffer = [0; 2048];
        let (length, from) = bounded(self.0.recv_from(&mut buffer)).await.unwrap();
        (Bytes::copy_from_slice(&buffer[..length]), from)
    }

    /// A BVLC-Result of success.
    async fn accept(&self, from: SocketAddr) {
        let result = [0x81, 0x00, 0x00, 0x06, 0x00, 0x00];
        self.0.send_to(&result, from).await.unwrap();
    }
}

/// What a client whose number comes from `source` sends for two Who-Is,
/// and the network number it holds then.
async fn two_who_is(source: NetworkNumberSource) -> (Vec<Sent>, Option<u16>) {
    let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let port = socket.local_addr().unwrap().port();
    let bbmd = Bbmd(socket);
    let mut transport = BipTransport::new(Ipv4Addr::LOCALHOST, 0, Ipv4Addr::LOCALHOST);
    transport.register_as_foreign_device(ForeignDeviceConfig {
        bbmd: (Ipv4Addr::LOCALHOST, port).into(),
        ttl: 600,
        renewal_interval: None,
    });
    let config = ClientConfig {
        interface: Ipv4Addr::LOCALHOST,
        port: 0,
        ..ClientConfig::default()
    };
    let options = ClientOptions::default().with_network_number(source);
    let client = BACnetClient::start_with_options(config, transport, options)
        .await
        .unwrap();
    let (registration, from) = bbmd.receive().await;
    assert_eq!(read(&registration), (REGISTER, None));
    bbmd.accept(from).await;
    wait_until("the registration to be accepted", async || {
        let state = client.transport().bvlc_client_snapshot();
        state.foreign_registration.last_outcome == Some(ForeignRegistrationOutcome::Accepted)
    })
    .await;
    let mut tap = client.transport().frame_tap().subscribe();

    client.who_is(Broadcast::Local, None).await.unwrap();
    client.who_is(Broadcast::Global, None).await.unwrap();
    let to = encode_bip_mac(Ipv4Addr::LOCALHOST.octets(), port);
    // An unlisted vendor's service 1, with no parameters.
    let mark = client.unconfirmed_request(&to[..], MARK, &[0x0A, 0x03, 0xE7, 0x19, 0x01]);
    mark.await.unwrap();

    let mut heard = Vec::new();
    loop {
        let (function, sent) = bbmd.next().await;
        if sent == Sent::Service(MARK) {
            break;
        }
        assert_eq!(function, BROADCAST, "{sent:?}");
        heard.push(sent);
    }
    assert_eq!(tapped(&mut tap), heard, "nothing went elsewhere");
    let number = client.network_number();
    // The address the client sent from is its own.
    let (_, own) = decode_bip_mac(client.local_mac()).unwrap();
    assert_eq!(from.port(), own);
    client.stop().await.unwrap();
    (heard, number)
}

/// What the client sent since the tap was opened, by the client's own
/// account, up to the mark: every datagram, wherever it went, but for the
/// registrations.
fn tapped(tap: &mut FrameTapReceiver) -> Vec<Sent> {
    std::iter::from_fn(|| tap.try_recv())
        .filter(|frame| frame.direction == TapDirection::Outbound)
        .filter_map(|frame| read(&frame.bytes).1)
        .filter(|sent| *sent != Sent::Service(MARK))
        .collect()
}

#[tokio::test]
async fn an_on_call_client_sends_one_datagram_for_a_who_is() {
    let (sent, number) = two_who_is(NetworkNumberSource::AskOnCall).await;
    assert_eq!(sent, [WHO_IS, WHO_IS]);
    assert_eq!(number, None);
}

#[tokio::test]
async fn a_client_given_its_number_sends_one_datagram_for_a_who_is() {
    let (sent, number) = two_who_is(NetworkNumberSource::Given(7)).await;
    assert_eq!(sent, [WHO_IS, WHO_IS]);
    assert_eq!(number, Some(7));
}

/// The default, unchanged, and what shows that this test would see the
/// question.
#[tokio::test]
async fn by_default_the_question_goes_ahead_of_the_first_who_is() {
    let (sent, number) = two_who_is(NetworkNumberSource::AskAsNeeded).await;
    assert_eq!(sent, [QUESTION, WHO_IS, WHO_IS]);
    assert_eq!(number, None);
}
