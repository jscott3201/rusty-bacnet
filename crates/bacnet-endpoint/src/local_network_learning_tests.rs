//! How an endpoint node learns its network's number (#2839): by the one
//! shared rule the standalone client and server learn by (#2826). Only the
//! answers to the node's own What-Is-Network-Number count, when they all
//! name one number, and a new number is taken only after no router on the
//! link answers that it routes there. The node's client follows the
//! node's number, so a forged announcement never makes it treat a device
//! behind a router as a station on this link.
use super::*;

/// A station on the link that is no router.
const FORGER: u8 = 66;

fn number_is(number: u16, flag: u8) -> Bytes {
    let [high, low] = number.to_be_bytes();
    Bytes::copy_from_slice(&[1, 0x80, 0x13, high, low, flag])
}

impl Endpoint {
    /// The node's number, as every sender of the node reads it.
    fn number(&self) -> Option<u16> {
        self.slot().get()
    }

    fn slot(&self) -> &bacnet_network::network_number::LocalNetworkNumber {
        self.node.egress.as_ref().unwrap().local_network_number()
    }

    /// Hand the node a Network-Number-Is broadcast from station `from`
    /// and let its Number task take it in.
    async fn hears(&self, from: u8, number: u16, flag: u8) {
        self.deliver(mac(from), number_is(number, flag), true).await;
        tokio::time::sleep(Duration::from_millis(1)).await;
    }

    /// The network messages the node broadcast since the last look.
    fn asked(&mut self) -> Vec<Vec<u8>> {
        let mut asked = Vec::new();
        while let Ok(sent) = self.sent.try_recv() {
            assert!(sent.link.is_empty(), "a link broadcast");
            asked.push(sent.npdu.to_vec());
        }
        asked
    }

    /// A read of the peer as a station on `network` behind the router goes
    /// out routed, with its DNET, to the router; the router's relayed
    /// answer completes it.
    async fn reads_through_the_router(&mut self, network: u16) {
        let read = self.read(routed_read(network));
        let (route, request) = self.request().await;
        assert_eq!(route, routed(mac(ROUTER), network));
        self.deliver_apdu(ack(&request, 3), mac(ROUTER), peer_on(network))
            .await;
        let answer = bounded_for(STEP, read).await.unwrap().unwrap();
        assert_eq!(answer.property_value, [0x21, 3]);
    }
}

/// One announcement nobody asked for, flagged configured, sets nothing: the
/// node asks, once, and with no answer in the window it holds no number.
/// This is also the link whose router is too old to answer
/// What-Is-Network-Number: the number stays unknown, and reads keep their
/// network numbers.
#[tokio::test(start_paused = true)]
async fn an_unsolicited_announcement_decides_nothing() {
    for role in KINDS {
        let mut endpoint = Endpoint::started(role, false).await;
        endpoint.hears(FORGER, REMOTE_NETWORK, 1).await;
        assert_eq!(endpoint.number(), None, "{role:?}: not taken as it comes");
        assert_eq!(
            endpoint.asked(),
            [WHAT_IS.to_vec()],
            "{role:?}: a cue to ask"
        );
        tokio::time::sleep(PAST_THE_WINDOW + THE_CHECK).await;
        assert_eq!(endpoint.number(), None, "{role:?}: nobody answered");
        // More of them inside the hold ask nothing more.
        for _ in 0..3 {
            endpoint.hears(FORGER, REMOTE_NETWORK, 1).await;
            tokio::time::sleep(Duration::from_secs(5)).await;
        }
        assert_eq!(endpoint.asked(), Vec::<Vec<u8>>::new(), "{role:?}");
        assert_eq!(endpoint.number(), None);
        assert_eq!(endpoint.slot().disagreements(), 0, "an unanswered window");
        endpoint.reads_through_the_router(REMOTE_NETWORK).await;
        endpoint.stop().await;
    }
}

/// The forgery of #2839: a station announces the number of a network the
/// node reaches through a router, flagged configured, and answers the
/// node's question too. The router check refuses the number, because a
/// router on the link routes there, so the node's client goes on
/// reading devices on that network through the router.
#[tokio::test(start_paused = true)]
async fn a_forged_number_never_makes_a_routed_device_local() {
    for role in KINDS {
        let mut endpoint = Endpoint::started(role, false).await;
        endpoint.hears(FORGER, REMOTE_NETWORK, 1).await;
        assert_eq!(endpoint.asked(), [WHAT_IS.to_vec()], "{role:?}");
        endpoint.hears(FORGER, REMOTE_NETWORK, 1).await;
        tokio::time::sleep(PAST_THE_WINDOW).await;
        assert_eq!(endpoint.number(), None, "{role:?}: the check comes first");
        let [high, low] = REMOTE_NETWORK.to_be_bytes();
        assert_eq!(endpoint.asked(), [vec![1, 0x80, 0x00, high, low]]);
        // The router's I-Am-Router-To-Network for that network.
        endpoint
            .deliver(
                mac(ROUTER),
                Bytes::copy_from_slice(&[1, 0x80, 0x01, high, low]),
                true,
            )
            .await;
        tokio::time::sleep(THE_CHECK + Duration::from_millis(100)).await;
        assert_eq!(endpoint.number(), None, "{role:?}: a router routes there");
        assert_eq!(endpoint.slot().disagreements(), 1, "{role:?}");
        endpoint.reads_through_the_router(REMOTE_NETWORK).await;
        endpoint.stop().await;
    }
}

/// The same forgery against a number the node learned honestly: the
/// learned number stays, and the routed network stays routed.
#[tokio::test(start_paused = true)]
async fn a_forged_number_never_replaces_a_learned_one_a_router_contradicts() {
    for role in KINDS {
        let mut endpoint = Endpoint::started(role, true).await;
        tokio::time::sleep(PAST_ANY_HOLD).await;
        endpoint.hears(FORGER, REMOTE_NETWORK, 1).await;
        assert_eq!(endpoint.asked(), [WHAT_IS.to_vec()], "{role:?}");
        endpoint.hears(FORGER, REMOTE_NETWORK, 1).await;
        tokio::time::sleep(PAST_THE_WINDOW).await;
        let [high, low] = REMOTE_NETWORK.to_be_bytes();
        assert_eq!(endpoint.asked(), [vec![1, 0x80, 0x00, high, low]]);
        endpoint
            .deliver(
                mac(ROUTER),
                Bytes::copy_from_slice(&[1, 0x80, 0x01, high, low]),
                true,
            )
            .await;
        tokio::time::sleep(THE_CHECK + Duration::from_millis(100)).await;
        assert_eq!(endpoint.number(), Some(THIS_NETWORK), "{role:?}");
        assert_eq!(endpoint.slot().disagreements(), 1, "{role:?}");
        endpoint.reads_through_the_router(REMOTE_NETWORK).await;
        endpoint.stop().await;
    }
}

/// Answers that name two numbers decide nothing, whatever their flags: the
/// node holds no number, asks no router, and counts the window.
#[tokio::test(start_paused = true)]
async fn answers_that_disagree_decide_nothing() {
    for role in KINDS {
        let mut endpoint = Endpoint::started(role, false).await;
        endpoint.hears(ROUTER, THIS_NETWORK, 0).await;
        assert_eq!(endpoint.asked(), [WHAT_IS.to_vec()], "{role:?}");
        endpoint.hears(ROUTER, THIS_NETWORK, 0).await;
        endpoint.hears(FORGER, REMOTE_NETWORK, 1).await;
        tokio::time::sleep(PAST_THE_WINDOW + THE_CHECK).await;
        assert_eq!(endpoint.number(), None, "{role:?}");
        assert_eq!(endpoint.slot().disagreements(), 1, "{role:?}");
        assert_eq!(endpoint.asked(), Vec::<Vec<u8>>::new(), "no router check");
        endpoint.stop().await;
    }
}

/// A registered Network Port's configured number is the node's whatever
/// it hears: announcements of another number, flagged configured or not,
/// change nothing, and the node asks nothing.
#[tokio::test(start_paused = true)]
async fn a_registered_ports_configured_number_is_untouched_and_asks_nothing() {
    let port = oid(ObjectType::NETWORK_PORT, 2);
    let identity = crate::DeviceIdentity::new(123, 42)
        .unwrap()
        .with_bip_port(2, THIS_NETWORK.into(), *host(SELF).ip(), PORT)
        .unwrap();
    let db = identity.build_database().unwrap();
    let mut endpoint = Endpoint::built(false, |node| {
        node.device(identity)
            .database(db)
            .registered_network_port(port)
            .server(crate::read_only_server())
    })
    .await;
    endpoint.start(false).await;
    for flag in [0, 1] {
        for _ in 0..3 {
            endpoint.hears(FORGER, REMOTE_NETWORK, flag).await;
        }
        tokio::time::sleep(PAST_THE_WINDOW + THE_CHECK).await;
        assert_eq!(endpoint.asked(), Vec::<Vec<u8>>::new(), "flag {flag}");
        assert_eq!(endpoint.number(), Some(THIS_NETWORK), "flag {flag}");
    }
    assert_eq!(endpoint.slot().disagreements(), 0);
    endpoint.reads_through_the_router(REMOTE_NETWORK).await;
    endpoint.stop().await;
}

/// How an application on a node keeps the question off the link altogether
/// (#3157): the node's registered Network Port has a configured number, and
/// the client leaves the asking to the application. A Who-Is is then one
/// frame, and an announcement of another number draws none.
#[tokio::test(start_paused = true)]
async fn a_configured_port_and_an_on_call_client_ask_nothing() {
    use bacnet_client::client::{Broadcast, ClientOptions, NetworkNumberSource};
    let port = oid(ObjectType::NETWORK_PORT, 2);
    let identity = crate::DeviceIdentity::new(123, 42)
        .unwrap()
        .with_bip_port(2, THIS_NETWORK.into(), *host(SELF).ip(), PORT)
        .unwrap();
    let db = identity.build_database().unwrap();
    let mut endpoint = Endpoint::built(false, |node| {
        node.device(identity)
            .database(db)
            .registered_network_port(port)
            .server(crate::read_only_server())
    })
    .await;
    endpoint.start(false).await;
    let options = ClientOptions::default().with_network_number(NetworkNumberSource::AskOnCall);
    let client = endpoint.node.client_with(options).unwrap();
    assert_eq!(client.network_number(), Some(THIS_NETWORK));
    client.who_is(Broadcast::Local, None).await.unwrap();
    let frames = endpoint.asked();
    assert_eq!(frames.len(), 1, "the Who-Is alone: {frames:?}");
    assert_ne!(frames[0], WHAT_IS);
    for _ in 0..3 {
        endpoint.hears(FORGER, REMOTE_NETWORK, 1).await;
        tokio::time::sleep(PAST_ANY_HOLD).await;
    }
    assert_eq!(endpoint.asked(), Vec::<Vec<u8>>::new());
    assert_eq!(client.network_number(), Some(THIS_NETWORK));
    drop(client);
    endpoint.stop().await;
}

/// The router answered the node's question, and a station names another
/// number, one no router routes to, right at the window's close: just
/// before it, the two answers disagree and decide nothing; just after it,
/// the announcement is one nobody asked for. Either way the station's
/// number is never the node's. (An answer stamped before the close that
/// reaches the owner after it is tested on the owner itself: here the
/// node's own tasks take every frame in order.)
#[tokio::test(start_paused = true)]
async fn an_answer_at_the_windows_close_never_moves_the_number() {
    const UNUSED: u16 = 99;
    for role in KINDS {
        for (late_by, number, disagreements) in [(-20_i64, None, 1), (20, Some(THIS_NETWORK), 0)] {
            let mut endpoint = Endpoint::started(role, false).await;
            endpoint.hears(ROUTER, THIS_NETWORK, 1).await;
            assert_eq!(endpoint.asked(), [WHAT_IS.to_vec()], "{role:?}");
            let asked = tokio::time::Instant::now();
            endpoint.hears(ROUTER, THIS_NETWORK, 1).await;
            let window = Duration::from_secs(12);
            let close = asked + window;
            let offset = Duration::from_millis(late_by.unsigned_abs());
            let then = if late_by < 0 {
                close - offset
            } else {
                close + offset
            };
            tokio::time::sleep_until(then).await;
            for _ in 0..3 {
                endpoint.hears(FORGER, UNUSED, 1).await;
            }
            tokio::time::sleep(PAST_THE_WINDOW + THE_CHECK).await;
            assert_eq!(endpoint.number(), number, "{role:?} {late_by}");
            assert_eq!(
                endpoint.slot().disagreements(),
                disagreements,
                "{role:?} {late_by}"
            );
            let [high, low] = UNUSED.to_be_bytes();
            assert!(
                !endpoint.asked().contains(&vec![1, 0x80, 0x00, high, low]),
                "{role:?} {late_by}: no router check for the station's number"
            );
            endpoint.stop().await;
        }
    }
}

/// An answer the node's own queue turned away, full, may have been the
/// one that disagreed: the number is refused. While the router check for
/// one agreed number listens, the node's client asks again and more
/// Number controls come than the owner's queue holds. The check's number is
/// refused, for what the node missed meanwhile, and so is the window of the
/// second question, whose answers the queue may have dropped.
#[tokio::test(start_paused = true)]
async fn an_answer_lost_to_the_nodes_full_queue_refuses_the_number() {
    let mut endpoint = Endpoint::started(Kind::Device, false).await;
    endpoint.hears(ROUTER, THIS_NETWORK, 1).await;
    endpoint.hears(ROUTER, THIS_NETWORK, 1).await;
    tokio::time::sleep(PAST_THE_WINDOW).await;
    let [high, low] = THIS_NETWORK.to_be_bytes();
    assert_eq!(
        endpoint.asked(),
        [WHAT_IS.to_vec(), vec![1, 0x80, 0x00, high, low]]
    );
    // The owner is listening for routers; another of the node's questions
    // goes out, and its answers flood the queue.
    let went = std::future::ready(Ok::<(), bacnet_types::error::Error>(()));
    endpoint.slot().asking(went).await.unwrap();
    let before = endpoint.slot().losses();
    for _ in 0..300 {
        endpoint.hears(ROUTER, THIS_NETWORK, 1).await;
    }
    assert!(
        endpoint.slot().losses() > before,
        "the queue turned some away"
    );
    tokio::time::sleep(THE_CHECK + PAST_THE_WINDOW + THE_CHECK).await;
    assert_eq!(endpoint.number(), None);
    assert_eq!(
        endpoint.slot().disagreements(),
        2,
        "the check, then the window"
    );
    assert_eq!(endpoint.asked(), Vec::<Vec<u8>>::new(), "no second check");
    endpoint.stop().await;
}
