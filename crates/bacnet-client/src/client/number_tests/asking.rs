//! When the client asks for its network's number (#2572): never at start,
//! and once on first need, before its first Who-Is or when it first stores
//! a routed row while the number is unknown. A client that only names
//! devices by address never asks. After that first question, each return
//! of the link while the number is still unknown asks once more; a question
//! that fails to send holds nothing back and doesn't count. Needs that come
//! together ask once, and the Number owner never waits on a question
//! already going out.
use super::local_routes::{
    PEER, REMOTE_NETWORK, ROUTER, THIS_NETWORK, i_am, relayed_from, send_to_client,
};
use super::*;
use crate::client::{BACnetClient, Broadcast, ClientConfig, ClientOptions};
use crate::discovery::RoutedDeviceConfig;
use bacnet_encoding::apdu::{Apdu, ComplexAck, SimpleAck};
use bacnet_npdu::NetworkMessageType;
use bacnet_transport::port::ReceivedNpdu;
use bacnet_transport::test_transport::{SendLog, SentFrame, TestTransport, TestTransportHandle};
use bacnet_types::MacAddr;
use bacnet_types::constructed::BACnetAddress;
use bacnet_types::enums::{
    ConfirmedServiceChoice, ObjectType, PropertyIdentifier, Segmentation, UnconfirmedServiceChoice,
};
use bacnet_types::error::Error;
use bacnet_types::primitives::ObjectIdentifier;
use bytes::Bytes;
use std::sync::Arc;
use tokio::sync::{Semaphore, mpsc, watch};
use tokio::time::Duration;

/// A started client over a link that reports its returns on `back`, and
/// takes the local Number controls when `numbers`.
pub(super) struct Site {
    pub(super) client: BACnetClient<TestTransport>,
    pub(super) inbound: mpsc::Sender<ReceivedNpdu>,
    pub(super) sent: SendLog,
    pub(super) handle: TestTransportHandle,
    back: watch::Sender<u64>,
}

pub(super) async fn open_site(numbers: bool) -> Site {
    open_site_with(numbers, ClientConfig::default()).await
}

/// [`open_site`] with the client's `config`.
pub(super) async fn open_site_with(numbers: bool, config: ClientConfig) -> Site {
    open_site_from(numbers, config, ClientOptions::default()).await
}

/// [`open_site_with`], with the client's `options` too.
pub(super) async fn open_site_from(
    numbers: bool,
    config: ClientConfig,
    options: ClientOptions,
) -> Site {
    let (inbound, receiver) = mpsc::channel(64);
    let (back, returns) = watch::channel(0);
    let mut transport = TestTransport::builder()
        .local_mac(&[1])
        .inbound(receiver)
        .link_returns(returns);
    if numbers {
        transport = transport.number_controls();
    }
    let handle = transport.handle();
    let transport = transport.build();
    let sent = transport.sent();
    let client = BACnetClient::start_with_options(config, transport, options)
        .await
        .unwrap();
    Site {
        client,
        inbound,
        sent,
        handle,
        back,
    }
}

/// Past the window the client gives the answers to its question: the
/// longest a node may hold its answer, 10 s, which outlasts the default
/// APDU timeout, the 2 s margin, and a little more (#2826).
pub(super) const PAST_THE_WINDOW: Duration = Duration::from_millis(12_100);

/// Past the router check after a window: the default APDU timeout, 6 s,
/// and a little more (#2826).
pub(super) const PAST_THE_CHECK: Duration = Duration::from_millis(6_100);

impl Site {
    /// Have `ROUTER` answer the client's latest question, which went less
    /// than a window ago, with `network` and `flag`, and wait for the
    /// window to close and for the router check that follows when the
    /// client holds routed rows on `network`, which no router answers: the
    /// client then holds `network` (#2826).
    pub(super) async fn answered(&self, network: u16, flag: u8) {
        broadcast_from(&self.inbound, &number(network, flag), &ROUTER).await;
        tokio::time::sleep(PAST_THE_WINDOW + PAST_THE_CHECK).await;
        assert_eq!(self.client.network_number(), Some(network));
    }

    /// Have the client ask, and `ROUTER` answer with `network` and `flag`.
    pub(super) async fn taught(&self, network: u16, flag: u8) {
        self.client.what_is_network_number(None).await.unwrap();
        self.answered(network, flag).await;
    }

    /// The link is back.
    pub(super) fn link_returns(&self) {
        self.back.send_modify(|count| *count += 1);
    }

    /// Give the client's tasks a turn, then the frames it has sent.
    pub(super) async fn settled(&self) -> Vec<SentFrame> {
        tokio::time::sleep(Duration::from_secs(1)).await;
        self.sent.frames()
    }

    /// Register Device `instance` as routed through `ROUTER` at `mac` on
    /// `network`.
    pub(super) async fn add_routed(&self, instance: u32, network: u16, mac: &[u8]) {
        let config = RoutedDeviceConfig {
            instance,
            router_mac: ROUTER.to_vec(),
            remote_network: network,
            remote_mac: mac.to_vec(),
            max_apdu_length: 480,
            segmentation_supported: Segmentation::NO_SEGMENTATION,
            max_segments_accepted: None,
        };
        self.client.add_routed_device(config).await.unwrap();
    }
}

/// `frame` is the client's question: a local broadcast of a bare
/// What-Is-Network-Number, with no DNET and no SNET (Clause 6.4.19).
pub(super) fn assert_ask(frame: &SentFrame) {
    assert!(frame.broadcast, "a broadcast");
    assert!(frame.mac.is_empty(), "to this link's broadcast");
    let npdu = frame.decode_npdu();
    assert_eq!(
        npdu.destination, None,
        "never sent with a remote destination"
    );
    assert_eq!(npdu.source, None);
    assert_eq!(
        npdu.message_type,
        Some(NetworkMessageType::WHAT_IS_NETWORK_NUMBER)
    );
    assert!(npdu.payload.is_empty());
}

/// `frame` carries a Who-Is.
pub(super) fn assert_who_is(frame: &SentFrame) {
    let Apdu::UnconfirmedRequest(request) = frame.apdu() else {
        panic!("an unconfirmed request: {frame:?}");
    };
    assert_eq!(request.service_choice, UnconfirmedServiceChoice::WHO_IS);
}

/// Nothing goes out at start, nor for requests that name a device by
/// address, nor when the link comes back before anything was asked: a
/// client that only reads and writes by address never asks.
#[tokio::test(start_paused = true)]
async fn nothing_is_asked_at_start_or_for_requests_by_address() {
    let site = open_site(true).await;
    assert!(site.settled().await.is_empty(), "no frame at start");
    site.link_returns();

    let station = BACnetAddress {
        network_number: 0,
        mac_address: MacAddr::from_slice(&PEER),
    };
    let object = ObjectIdentifier::new(ObjectType::ANALOG_VALUE, 1).unwrap();
    let write = site.client.write_property(
        &PEER,
        object,
        PropertyIdentifier::PRESENT_VALUE,
        None,
        vec![0x44, 0x42, 0xA0, 0x00, 0x00],
        None,
    );
    let read = site.client.confirmed_request(
        &station,
        ConfirmedServiceChoice::READ_PROPERTY,
        &[0x0C, 0x00, 0x80, 0x00, 0x01, 0x19, 0x55],
    );
    let peer = async {
        for index in 0..2 {
            site.sent.wait_for_len(index + 1).await;
            let frame = site.sent.frame(index);
            assert_eq!(frame.mac.as_slice(), PEER, "frame {index} to the device");
            let Apdu::ConfirmedRequest(request) = frame.apdu() else {
                panic!("frame {index} is a confirmed request, not a question");
            };
            let answer = if request.service_choice == ConfirmedServiceChoice::WRITE_PROPERTY {
                Apdu::SimpleAck(SimpleAck {
                    invoke_id: request.invoke_id,
                    service_choice: request.service_choice,
                })
            } else {
                Apdu::ComplexAck(ComplexAck {
                    segmented: false,
                    more_follows: false,
                    invoke_id: request.invoke_id,
                    sequence_number: None,
                    proposed_window_size: None,
                    service_choice: request.service_choice,
                    service_ack: Bytes::from_static(&[0x0C]),
                })
            };
            send_to_client(&site.inbound, &answer, &PEER, None).await;
        }
    };
    let (written, read, ()) = bounded(async { tokio::join!(write, read, peer) }).await;
    written.unwrap();
    read.unwrap();
    assert_eq!(
        site.settled().await.len(),
        2,
        "two requests and nothing else"
    );
    site.client.stop().await.unwrap();
}

/// The first Who-Is, of any scope, goes after one question; no later one
/// does. A link that takes no Number controls is never asked.
#[tokio::test(start_paused = true)]
async fn the_first_who_is_goes_after_one_question_and_no_other_does() {
    let site = open_site(true).await;
    site.client.who_is(Broadcast::Global, None).await.unwrap();
    let frames = site.sent.frames();
    assert_eq!(frames.len(), 2, "{frames:?}");
    assert_ask(&frames[0]);
    assert_who_is(&frames[1]);
    site.client.who_is(Broadcast::Global, None).await.unwrap();
    site.client
        .who_is(Broadcast::Network(REMOTE_NETWORK), None)
        .await
        .unwrap();
    site.client.who_is_directed(&PEER, None).await.unwrap();
    let frames = site.settled().await;
    assert_eq!(frames.len(), 5, "{frames:?}");
    frames[1..].iter().for_each(assert_who_is);
    site.client.stop().await.unwrap();

    let site = open_site(false).await;
    site.client.who_is(Broadcast::Global, None).await.unwrap();
    let frames = site.settled().await;
    assert_eq!(frames.len(), 1, "{frames:?}");
    assert_who_is(&frames[0]);
    site.client.stop().await.unwrap();
}

/// A local I-Am asks nothing; the first routed row the client stores while
/// the number is unknown asks once, through the Number owner, and a later
/// routed row or Who-Is asks nothing more.
#[tokio::test(start_paused = true)]
async fn the_first_routed_i_am_asks_once() {
    let site = open_site(true).await;
    send_to_client(&site.inbound, &i_am(8), &PEER, None).await;
    assert!(
        site.settled().await.is_empty(),
        "a local device asks nothing"
    );
    for (instance, station) in [(10, [4]), (11, [5])] {
        let routed = relayed_from(REMOTE_NETWORK, &station);
        send_to_client(&site.inbound, &i_am(instance), &ROUTER, routed).await;
    }
    let frames = site.settled().await;
    assert_eq!(frames.len(), 1, "{frames:?}");
    assert_ask(&frames[0]);
    site.client.who_is(Broadcast::Global, None).await.unwrap();
    let frames = site.settled().await;
    assert_eq!(frames.len(), 2, "{frames:?}");
    assert_who_is(&frames[1]);
    site.client.stop().await.unwrap();
}

/// `add_routed_device` asks too, once, while the number is unknown.
#[tokio::test(start_paused = true)]
async fn the_first_routed_registration_asks_once() {
    let site = open_site(true).await;
    site.add_routed(10, REMOTE_NETWORK, &[4]).await;
    let frames = site.sent.frames();
    assert_eq!(frames.len(), 1, "asked before the call returned");
    assert_ask(&frames[0]);
    site.add_routed(11, REMOTE_NETWORK, &[5]).await;
    site.client.who_is(Broadcast::Global, None).await.unwrap();
    let frames = site.settled().await;
    assert_eq!(frames.len(), 2, "{frames:?}");
    assert_who_is(&frames[1]);
    site.client.stop().await.unwrap();
}

/// A question that fails to send holds the Who-Is back no more than one
/// that goes, and isn't counted: the next Who-Is asks again.
#[tokio::test(start_paused = true)]
async fn a_failed_question_holds_no_who_is_back_and_is_asked_again() {
    let site = open_site(true).await;
    site.handle.fail_next_send();
    site.client.who_is(Broadcast::Global, None).await.unwrap();
    site.client.who_is(Broadcast::Global, None).await.unwrap();
    site.client.who_is(Broadcast::Global, None).await.unwrap();
    let frames = site.settled().await;
    assert_eq!(frames.len(), 5, "{frames:?}");
    assert_ask(&frames[0]);
    assert_who_is(&frames[1]);
    assert_ask(&frames[2]);
    assert_who_is(&frames[3]);
    assert_who_is(&frames[4]);
    site.client.stop().await.unwrap();
}

/// A return of the link asks again only once the client has asked, and
/// only while the number is still unknown: one question per return.
#[tokio::test(start_paused = true)]
async fn a_link_return_asks_again_after_a_first_question_while_unknown() {
    let site = open_site(true).await;
    site.link_returns();
    assert!(site.settled().await.is_empty(), "nothing asked yet");
    site.client.who_is(Broadcast::Global, None).await.unwrap();
    for asks in [3, 4] {
        site.link_returns();
        let frames = site.settled().await;
        assert_eq!(frames.len(), asks, "{frames:?}");
        assert_ask(&frames[asks - 1]);
    }
    site.answered(THIS_NETWORK, 0).await;
    site.link_returns();
    let frames = site.settled().await;
    // The fifth is the router check before the number was taken (#2826).
    assert_eq!(frames.len(), 5, "a known number is not asked for");
    site.client.stop().await.unwrap();
}

/// The case #2572 is about, end to end: a router relays a device's I-Am
/// back onto its own network before the client knows the network's number,
/// and the device is ambiguous. The routed row asks; the answer resolves
/// it, with no second relay: the device is one local row, and a request to
/// it by instance goes to its MAC.
#[tokio::test(start_paused = true)]
async fn a_relayed_device_is_one_device_once_the_answer_comes() {
    let site = open_site(true).await;
    send_to_client(&site.inbound, &i_am(9), &PEER, None).await;
    let echo = relayed_from(THIS_NETWORK, &PEER);
    send_to_client(&site.inbound, &i_am(9), &ROUTER, echo).await;
    bounded(site.sent.wait_for_len(1)).await;
    assert_ask(&site.sent.frame(0));
    assert!(matches!(
        site.client.get_device(9).await,
        Err(Error::AmbiguousDevice { instance: 9, .. })
    ));

    site.answered(THIS_NETWORK, 0).await;
    let device = site
        .client
        .get_device(9)
        .await
        .unwrap()
        .expect("one device");
    assert!(device.is_local());
    assert_eq!(device.mac_address.as_slice(), PEER);

    let to = site.client.resolve_device(9).await.unwrap();
    let write = site.client.write_property(
        &to,
        ObjectIdentifier::new(ObjectType::ANALOG_VALUE, 1).unwrap(),
        PropertyIdentifier::PRESENT_VALUE,
        None,
        vec![0x44, 0x42, 0xA0, 0x00, 0x00],
        None,
    );
    // The routed row on this network had the client check that no router
    // routes to it before taking it (#2826).
    let check = site.sent.frame(1).decode_npdu();
    assert_eq!(
        check.message_type,
        Some(NetworkMessageType::WHO_IS_ROUTER_TO_NETWORK)
    );
    let peer = async {
        site.sent.wait_for_len(3).await;
        let frame = site.sent.frame(2);
        assert_eq!(frame.mac.as_slice(), PEER, "to the device's own MAC");
        assert_eq!(frame.decode_npdu().destination, None, "with no DNET");
        let Apdu::ConfirmedRequest(request) = frame.apdu() else {
            panic!("a confirmed request");
        };
        let ack = Apdu::SimpleAck(SimpleAck {
            invoke_id: request.invoke_id,
            service_choice: request.service_choice,
        });
        send_to_client(&site.inbound, &ack, &PEER, None).await;
    };
    let (result, ()) = bounded(async { tokio::join!(write, peer) }).await;
    result.unwrap();
    site.client.stop().await.unwrap();
}

/// A started client whose questions wait in the send until the test lets
/// them go: `entered` gains a permit as each reaches it, and each takes one
/// of `gate`'s.
pub(super) struct Gated {
    pub(super) client: BACnetClient<TestTransport>,
    pub(super) inbound: mpsc::Sender<ReceivedNpdu>,
    pub(super) sent: SendLog,
    pub(super) entered: Arc<Semaphore>,
    pub(super) gate: Arc<Semaphore>,
    /// The link's returns, which the client asks again on while the number
    /// is unknown.
    pub(super) back: watch::Sender<u64>,
}

pub(super) async fn gated() -> Gated {
    gated_with(ClientOptions::default()).await
}

/// [`gated`], with the client's `options`.
pub(super) async fn gated_with(options: ClientOptions) -> Gated {
    let (inbound, receiver) = mpsc::channel(64);
    let (back, returns) = watch::channel(0);
    let entered = Arc::new(Semaphore::new(0));
    let gate = Arc::new(Semaphore::new(0));
    let (reached, held) = (Arc::clone(&entered), Arc::clone(&gate));
    let transport = TestTransport::builder()
        .local_mac(&[1])
        .inbound(receiver)
        .number_controls()
        .link_returns(returns)
        .on_send(move |frame| {
            let (reached, held) = (Arc::clone(&reached), Arc::clone(&held));
            async move {
                if frame.broadcast && frame.npdu.as_ref() == QUERY {
                    reached.add_permits(1);
                    held.acquire().await.unwrap().forget();
                }
                Ok(())
            }
        })
        .build();
    let sent = transport.sent();
    let client = BACnetClient::start_with_options(ClientConfig::default(), transport, options)
        .await
        .unwrap();
    Gated {
        client,
        inbound,
        sent,
        entered,
        gate,
        back,
    }
}

impl Gated {
    /// How many questions the client has sent, held ones included.
    pub(super) fn asks(&self) -> usize {
        let frames = self.sent.frames();
        frames.iter().filter(|frame| frame.npdu == QUERY).count()
    }
}

/// Two Who-Is at once, the first one's question held in its send: the
/// second waits for it rather than ask too, so one question goes, then
/// both Who-Is.
#[tokio::test(start_paused = true)]
async fn two_who_is_at_once_ask_once() {
    let site = gated().await;
    let driver = async {
        site.entered.acquire().await.unwrap().forget();
        // Let the second Who-Is reach the question too.
        tokio::time::sleep(Duration::from_millis(10)).await;
        site.gate.add_permits(10);
    };
    let (first, second, ()) = bounded(async {
        tokio::join!(
            site.client.who_is(Broadcast::Global, None),
            site.client.who_is(Broadcast::Global, None),
            driver
        )
    })
    .await;
    first.unwrap();
    second.unwrap();
    let frames = site.sent.frames();
    assert_eq!(site.asks(), 1, "{frames:?}");
    assert_eq!(frames.len(), 3, "{frames:?}");
    assert_ask(&frames[0]);
    frames[1..].iter().for_each(assert_who_is);
    site.client.stop().await.unwrap();
}

/// A routed I-Am while a Who-Is's question is held in its send: the Number
/// owner finds the question going out and asks nothing, and meanwhile keeps
/// taking announcements. The question was noted before its send, so an
/// answer to it counts, and the number it teaches is known when the window
/// closes, before the held question even goes.
#[tokio::test(start_paused = true)]
async fn the_owner_neither_asks_twice_nor_stops_while_a_question_is_held() {
    let site = gated().await;
    let driver = async {
        site.entered.acquire().await.unwrap().forget();
        let routed = relayed_from(REMOTE_NETWORK, &[4]);
        send_to_client(&site.inbound, &i_am(10), &ROUTER, routed).await;
        tokio::time::sleep(Duration::from_millis(10)).await;
        inject(&site.inbound, &number(THIS_NETWORK, 0), true).await;
        tokio::time::sleep(PAST_THE_WINDOW + PAST_THE_CHECK).await;
        assert_eq!(site.client.network_number(), Some(THIS_NETWORK));
        assert_eq!(site.asks(), 1, "the held question alone");
        site.gate.add_permits(10);
    };
    // Bounded past the window the driver waits out.
    let both = async { tokio::join!(site.client.who_is(Broadcast::Global, None), driver) };
    let (who_is, ()) = tokio::time::timeout(Duration::from_secs(30), both)
        .await
        .expect("the held question goes once released");
    who_is.unwrap();
    tokio::time::sleep(Duration::from_secs(1)).await;
    let frames = site.sent.frames();
    assert_eq!(site.asks(), 1, "{frames:?}");
    // The question, the router check before the number was taken (#2826),
    // and the Who-Is.
    assert_eq!(frames.len(), 3, "{frames:?}");
    site.client.stop().await.unwrap();
}

/// A Who-Is given up while its question is held in the send leaves the
/// lock free and nothing counted as asked: a routed I-Am then has the
/// owner ask, and once that question went, the next Who-Is asks nothing.
#[tokio::test(start_paused = true)]
async fn a_who_is_given_up_mid_question_leaves_the_asking_whole() {
    let site = gated().await;
    let given_up = tokio::time::timeout(
        Duration::from_millis(100),
        site.client.who_is(Broadcast::Global, None),
    );
    assert!(given_up.await.is_err(), "held in the send, then dropped");
    assert_eq!(site.asks(), 1, "the held question was logged");
    site.gate.add_permits(10);
    let routed = relayed_from(REMOTE_NETWORK, &[4]);
    send_to_client(&site.inbound, &i_am(10), &ROUTER, routed).await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(site.asks(), 2, "{:?}", site.sent.frames());
    site.client.who_is(Broadcast::Global, None).await.unwrap();
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(site.asks(), 2, "asked once it went");
    assert_eq!(site.sent.frames().len(), 3);
    site.client.stop().await.unwrap();
}

/// The caller's own What-Is-Network-Number is the client's question: the
/// next Who-Is goes without another.
#[tokio::test(start_paused = true)]
async fn a_question_the_caller_sent_counts() {
    let site = open_site(true).await;
    site.client.what_is_network_number(None).await.unwrap();
    site.client.who_is(Broadcast::Global, None).await.unwrap();
    let frames = site.settled().await;
    assert_eq!(frames.len(), 2, "{frames:?}");
    assert_ask(&frames[0]);
    assert_who_is(&frames[1]);
    site.client.stop().await.unwrap();
}

/// A Who-Is the network layer refuses, to network 0 or 65535, sends
/// nothing, its question included; the next Who-Is is still the first to
/// ask.
#[tokio::test(start_paused = true)]
async fn a_refused_who_is_asks_nothing() {
    let site = open_site(true).await;
    for network in [0, u16::MAX] {
        let refused = site.client.who_is(Broadcast::Network(network), None).await;
        assert!(refused.is_err(), "network {network}");
    }
    assert!(site.settled().await.is_empty(), "nothing sent");
    site.client.who_is(Broadcast::Global, None).await.unwrap();
    let frames = site.settled().await;
    assert_eq!(frames.len(), 2, "{frames:?}");
    assert_ask(&frames[0]);
    assert_who_is(&frames[1]);
    site.client.stop().await.unwrap();
}

/// A Who-Is polled once while another's question is held in its send, and
/// never again, holds the asking for nobody once that question goes
/// (#2759): a third Who-Is, polled, goes without asking. It waited behind
/// the parked one for good while the asking's lock was Tokio's fair mutex.
#[tokio::test(start_paused = true)]
async fn a_parked_who_is_holds_the_asking_for_nobody() {
    use std::task::{Context, Waker};
    let site = gated().await;
    let (go, gone) = tokio::sync::oneshot::channel();
    let mut parked = Box::pin(site.client.who_is(Broadcast::Global, None));
    let driver = async {
        site.entered.acquire().await.unwrap().forget();
        let noop = &mut Context::from_waker(Waker::noop());
        assert!(parked.as_mut().poll(noop).is_pending());
        go.send(()).unwrap();
        tokio::time::sleep(Duration::from_millis(10)).await;
        site.gate.add_permits(10);
    };
    let third = async {
        gone.await.unwrap();
        site.client.who_is(Broadcast::Global, None).await
    };
    let (first, (), third) =
        bounded(async { tokio::join!(site.client.who_is(Broadcast::Global, None), driver, third) })
            .await;
    first.unwrap();
    third.unwrap();
    let frames = site.sent.frames();
    assert_eq!(site.asks(), 1, "{frames:?}");
    assert_eq!(frames.len(), 3, "{frames:?}");
    assert_ask(&frames[0]);
    frames[1..].iter().for_each(assert_who_is);
    bounded(parked).await.unwrap();
    assert_eq!(site.asks(), 1, "the parked Who-Is asks nothing either");
    site.client.stop().await.unwrap();
}
