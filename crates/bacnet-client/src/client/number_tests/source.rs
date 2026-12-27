//! Who gives the client its network's number (#3157,
//! [`NetworkNumberSource`]): a client that leaves the asking to the
//! application, or was given the number, sends no question but the one
//! `what_is_network_number` is called for, in every place where a client
//! that asks as needed would.
use super::asking::{
    PAST_THE_CHECK, PAST_THE_WINDOW, Site, assert_ask, assert_who_is, open_site_from,
};
use super::local_routes::{
    PEER, REMOTE_NETWORK, ROUTER, THIS_NETWORK, i_am, relayed_from, send_to_client,
};
use super::*;
use crate::client::{BACnetClient, Broadcast, ClientConfig, ClientOptions, NetworkNumberSource};
use bacnet_network::layer::NetworkReport;
use bacnet_network::router::{BACnetRouter, RouterApplicationPorts, RouterOptions, RouterPort};
use bacnet_npdu::NetworkMessageType;
use bacnet_transport::port::TransportPort;
use bacnet_transport::test_transport::TestTransport;
use bacnet_types::error::Error;
use tokio::sync::mpsc;
use tokio::time::{Duration, sleep};

/// Longer than any hold between the questions announcements call for.
const PAST_ANY_HOLD: Duration = Duration::from_secs(1_800);

/// A client whose number comes from `source`, on a link that takes the
/// Number controls when `numbers`.
async fn site_on(numbers: bool, source: NetworkNumberSource) -> Site {
    let options = ClientOptions::default().with_network_number(source);
    open_site_from(numbers, ClientConfig::default(), options).await
}

async fn site(source: NetworkNumberSource) -> Site {
    site_on(true, source).await
}

/// `client` starts on a link of its own from `source`, or says why not;
/// how many times the link was started.
async fn started(source: NetworkNumberSource) -> (Result<(), Error>, usize) {
    let transport = TestTransport::new();
    let link = transport.handle();
    let options = ClientOptions::default().with_network_number(source);
    let client = BACnetClient::start_with_options(ClientConfig::default(), transport, options);
    let result = match client.await {
        Ok(client) => client.stop().await,
        Err(error) => Err(error),
    };
    (result, link.starts())
}

fn refusal(result: Result<(), Error>) -> String {
    match result {
        Err(Error::InvalidConfig(refusal)) => refusal.to_string(),
        other => panic!("refused as a setting, not {other:?}"),
    }
}

/// Each need that has the default client ask, and each return of the link:
/// neither other source sends a frame for any of them, and each Who-Is is
/// one frame.
#[tokio::test(start_paused = true)]
async fn on_call_and_given_ask_for_no_need_of_the_clients() {
    for source in [
        NetworkNumberSource::AskOnCall,
        NetworkNumberSource::Given(THIS_NETWORK),
    ] {
        let site = site(source).await;
        site.link_returns();
        assert!(site.settled().await.is_empty(), "{source:?}: at start");
        // A routed device, told and heard.
        site.add_routed(10, REMOTE_NETWORK, &[4]).await;
        let routed = relayed_from(REMOTE_NETWORK, &[5]);
        send_to_client(&site.inbound, &i_am(11), &ROUTER, routed).await;
        assert!(site.settled().await.is_empty(), "{source:?}: routed rows");
        assert!(site.client.get_device(11).await.unwrap().is_some());
        site.link_returns();
        assert!(site.settled().await.is_empty(), "{source:?}: link return");
        // Every scope of a Who-Is.
        site.client.who_is(Broadcast::Local, None).await.unwrap();
        site.client.who_is(Broadcast::Global, None).await.unwrap();
        let remote = Broadcast::Network(REMOTE_NETWORK);
        site.client.who_is(remote, None).await.unwrap();
        site.client.who_is_directed(&PEER, None).await.unwrap();
        site.link_returns();
        let frames = site.settled().await;
        assert_eq!(frames.len(), 4, "{source:?}: {frames:?}");
        frames.iter().for_each(assert_who_is);
        site.client.stop().await.unwrap();
    }
}

/// The application's question is its own: the link going and coming back
/// repeats nothing, however often, though the number is still unknown.
#[tokio::test(start_paused = true)]
async fn an_on_call_question_is_not_repeated_when_the_link_returns() {
    let site = site(NetworkNumberSource::AskOnCall).await;
    site.client.what_is_network_number(None).await.unwrap();
    let frames = site.settled().await;
    assert_eq!(frames.len(), 1, "{frames:?}");
    assert_ask(&frames[0]);
    for _ in 0..3 {
        site.link_returns();
        sleep(PAST_THE_WINDOW).await;
    }
    let frames = site.settled().await;
    assert_eq!(frames.len(), 1, "nothing after the call: {frames:?}");
    assert_eq!(site.client.network_number(), None);
    // The next call asks again.
    site.client.what_is_network_number(None).await.unwrap();
    assert_eq!(site.settled().await.len(), 2);
    site.client.stop().await.unwrap();
}

/// An announcement nobody asked for has an on-call client send nothing and
/// take nothing, however often it comes. The application hears it and may
/// ask; the answer to that is taken, after the router check, as any
/// client's is.
#[tokio::test(start_paused = true)]
async fn an_unasked_announcement_reaches_the_application_and_sends_nothing() {
    let site = site(NetworkNumberSource::AskOnCall).await;
    let mut reports = site.client.network_reports();
    for _ in 0..3 {
        broadcast_from(&site.inbound, &number(THIS_NETWORK, 1), &ROUTER).await;
        let heard = bounded(reports.recv()).await.unwrap();
        assert!(
            matches!(
                heard.report,
                NetworkReport::NetworkNumberIs { network, .. } if network == THIS_NETWORK
            ),
            "{heard:?}"
        );
        sleep(PAST_ANY_HOLD).await;
    }
    assert!(site.settled().await.is_empty(), "{:?}", site.sent.frames());
    assert_eq!(site.client.network_number(), None);
    assert_eq!(site.client.network_number_disagreements(), 0);

    site.taught(THIS_NETWORK, 1).await;
    let frames = site.sent.frames();
    assert_eq!(frames.len(), 2, "{frames:?}");
    assert_ask(&frames[0]);
    assert_eq!(
        frames[1].decode_npdu().message_type,
        Some(NetworkMessageType::WHO_IS_ROUTER_TO_NETWORK),
        "the check before a new number is taken"
    );
    site.client.stop().await.unwrap();
}

/// What the unknown number costs, as the type's docs say it: a device whose
/// I-Am a router relays back from this network has two addresses, until the
/// application asks and is answered.
#[tokio::test(start_paused = true)]
async fn on_call_a_relayed_device_stays_ambiguous_until_the_application_asks() {
    let site = site(NetworkNumberSource::AskOnCall).await;
    send_to_client(&site.inbound, &i_am(9), &PEER, None).await;
    let echo = relayed_from(THIS_NETWORK, &PEER);
    send_to_client(&site.inbound, &i_am(9), &ROUTER, echo).await;
    assert!(site.settled().await.is_empty(), "nothing asked");
    sleep(Duration::from_secs(60)).await;
    assert!(matches!(
        site.client.get_device(9).await,
        Err(Error::AmbiguousDevice { instance: 9, .. })
    ));
    site.taught(THIS_NETWORK, 0).await;
    let device = site.client.get_device(9).await.unwrap().unwrap();
    assert!(device.is_local());
    assert_eq!(device.mac_address.as_slice(), PEER);
    site.client.stop().await.unwrap();
}

/// A given number is the client's from its start: no number heard from the
/// link replaces it, asked for or not, whatever its flag, and nothing is
/// sent or counted for one.
#[tokio::test(start_paused = true)]
async fn a_given_number_is_kept_against_every_number_heard() {
    let site = site(NetworkNumberSource::Given(THIS_NETWORK)).await;
    assert_eq!(site.client.network_number(), Some(THIS_NETWORK));
    for flag in [0, 1] {
        for _ in 0..2 {
            let other = number(REMOTE_NETWORK, flag);
            broadcast_from(&site.inbound, &other, &ROUTER).await;
        }
        sleep(PAST_ANY_HOLD).await;
        assert_eq!(site.client.network_number(), Some(THIS_NETWORK), "{flag}");
    }
    assert!(site.settled().await.is_empty(), "{:?}", site.sent.frames());

    // The application may still ask; the answer changes nothing either.
    site.client.what_is_network_number(None).await.unwrap();
    let other = number(REMOTE_NETWORK, 1);
    broadcast_from(&site.inbound, &other, &ROUTER).await;
    sleep(PAST_THE_WINDOW + PAST_THE_CHECK).await;
    assert_eq!(site.client.network_number(), Some(THIS_NETWORK));
    let frames = site.settled().await;
    assert_eq!(frames.len(), 1, "the question alone: {frames:?}");
    assert_ask(&frames[0]);
    assert_eq!(site.client.network_number_disagreements(), 0);
    site.client.stop().await.unwrap();
}

/// Another device that asks is answered with the given number, flagged as
/// configured, from the client's start.
#[tokio::test(start_paused = true)]
async fn a_given_number_answers_other_devices_as_configured() {
    let site = site(NetworkNumberSource::Given(THIS_NETWORK)).await;
    // To this client alone, so it answers at once.
    inject(&site.inbound, QUERY, false).await;
    let frames = site.settled().await;
    assert_eq!(frames.len(), 1, "{frames:?}");
    assert!(frames[0].broadcast);
    assert_eq!(frames[0].npdu.as_ref(), number(THIS_NETWORK, 1));
    site.client.stop().await.unwrap();
}

/// A device relayed back from the given network is this link's, from its
/// first I-Am and on a link that takes no Number controls too.
#[tokio::test(start_paused = true)]
async fn a_given_number_makes_a_relayed_device_local_at_once() {
    for numbers in [true, false] {
        let site = site_on(numbers, NetworkNumberSource::Given(THIS_NETWORK)).await;
        assert_eq!(site.client.network_number(), Some(THIS_NETWORK));
        let echo = relayed_from(THIS_NETWORK, &PEER);
        send_to_client(&site.inbound, &i_am(9), &ROUTER, echo).await;
        assert!(site.settled().await.is_empty());
        let device = site.client.get_device(9).await.unwrap().unwrap();
        assert!(device.is_local(), "{numbers}: {device:?}");
        assert_eq!(device.mac_address.as_slice(), PEER);
        // Registered by number, it is local too.
        site.add_routed(10, THIS_NETWORK, &[4]).await;
        let device = site.client.get_device(10).await.unwrap().unwrap();
        assert!(device.is_local(), "{numbers}: {device:?}");
        site.client.stop().await.unwrap();
    }
}

/// 0 and 65535 are no network's number: refused before the link starts.
/// The two ends of the range between them are taken.
#[tokio::test(start_paused = true)]
async fn a_given_number_no_network_can_have_is_refused() {
    for number in [0, u16::MAX] {
        let (result, starts) = started(NetworkNumberSource::Given(number)).await;
        let text = refusal(result);
        assert!(text.contains(&format!("number {number};")), "{text}");
        assert!(text.contains("1..=65534"), "{text}");
        assert_eq!(starts, 0, "{number}");
    }
    for number in [1, u16::MAX - 1] {
        let (result, starts) = started(NetworkNumberSource::Given(number)).await;
        result.unwrap();
        assert_eq!(starts, 1, "{number}");
    }
}

/// A router's application port is on each of the router's networks: no one
/// number is its own, so a given one is refused there, a number of one of
/// those networks included. The other sources start.
#[tokio::test]
async fn a_given_number_is_refused_on_a_routers_application_port() {
    for source in [
        NetworkNumberSource::Given(1),
        NetworkNumberSource::Given(7),
        NetworkNumberSource::AskOnCall,
        NetworkNumberSource::AskAsNeeded,
    ] {
        // Each link stays open while its sender is held.
        let (ports, _inbound): (Vec<_>, Vec<_>) = [1, 2]
            .into_iter()
            .map(|network| {
                let (inbound, receiver) = mpsc::channel(4);
                let link = TestTransport::builder()
                    .local_mac(&[network])
                    .inbound(receiver)
                    .build();
                (RouterPort::new(link, u16::from(network)), inbound)
            })
            .unzip();
        let started = BACnetRouter::start(ports, RouterOptions::new())
            .await
            .unwrap();
        let (mut router, RouterApplicationPorts { client, .. }, _) =
            started.into_application_ports();
        assert_eq!(client.attached_networks(), [1, 2]);
        let options = ClientOptions::default().with_network_number(source);
        let result = BACnetClient::start_with_options(ClientConfig::default(), client, options);
        match (source, result.await) {
            (NetworkNumberSource::Given(_), result) => {
                let text = refusal(result.map(|_| ()));
                assert!(text.contains("router's application port"), "{text}");
                assert!(text.contains("every one of the router's networks"));
            }
            (_, client) => client.unwrap().stop().await.unwrap(),
        }
        router.stop().await.unwrap();
    }
}
