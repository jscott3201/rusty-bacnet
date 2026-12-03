//! How a server learns its network's number (#2839): by the one shared
//! rule the client learns by (#2826). Only the answers to its own
//! What-Is-Network-Number count, when they all name one number, and a new
//! number is taken only after no router on the link answers that it routes
//! there. An announcement nobody asked for only has the server ask. A
//! registered Network Port's configured number is never touched.
use super::*;

/// A station on the link that is no router.
const STRANGER: [u8; 6] = [10, 0, 0, 66, 0xBA, 0xC0];

/// A router's announcement (I-Am-Router-To-Network) that it reaches
/// `network`.
fn i_am_router_to(network: u16) -> Vec<u8> {
    let [high, low] = network.to_be_bytes();
    vec![1, 0x80, 0x01, high, low]
}

impl Started {
    /// The number the server's senders read.
    fn number(&self) -> Option<u16> {
        self.server.test_network().local_network_number().get()
    }

    /// How many windows decided nothing, or had their number refused.
    fn disagreements(&self) -> u64 {
        self.server
            .test_network()
            .local_network_number()
            .disagreements()
    }

    /// Hand the server a broadcast control from `source` and let its worker
    /// take it in.
    async fn hears(&self, npdu: &[u8], source: &[u8]) {
        self.feed_from(npdu, source, true).await;
        tokio::time::sleep(Duration::from_millis(1)).await;
    }

    /// The network messages the server broadcast since the last look.
    fn asked(&self) -> Vec<Vec<u8>> {
        self.sent
            .take()
            .iter()
            .map(|frame| {
                assert!(frame.broadcast, "{frame:?}");
                frame.npdu.to_vec()
            })
            .collect()
    }
}

/// One announcement nobody asked for, flagged configured, sets nothing: the
/// server asks, once, and with no answer in the window it holds no number.
/// More of them inside the hold draw no more questions. This is also the
/// link whose router is too old to answer What-Is-Network-Number: the
/// number stays unknown, and requests keep their network numbers.
#[tokio::test(start_paused = true)]
async fn an_unsolicited_announcement_decides_nothing() {
    let started = Started::new(database(vec![numbered_recipients()]), None).await;
    started
        .hears(&number_is(REMOTE_NETWORK, 1), &STRANGER)
        .await;
    assert_eq!(started.number(), None, "not taken as it comes");
    assert_eq!(started.asked(), [WHAT_IS.to_vec()], "a cue to ask");
    tokio::time::sleep(PAST_THE_WINDOW + PAST_THE_CHECK).await;
    assert_eq!(started.number(), None, "nobody answered the question");
    assert_eq!(started.disagreements(), 0, "an unanswered window");

    // Announcements that keep coming outside the window ask nothing more
    // until the hold is over, and still set nothing.
    for _ in 0..5 {
        started
            .hears(&number_is(REMOTE_NETWORK, 1), &STRANGER)
            .await;
        tokio::time::sleep(Duration::from_secs(5)).await;
    }
    assert_eq!(
        started.asked(),
        Vec::<Vec<u8>>::new(),
        "one question per hold"
    );
    assert_eq!(started.number(), None);
    // Asked of the server alone, it has no number to answer with.
    started.feed(WHAT_IS, false).await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(started.asked(), Vec::<Vec<u8>>::new());
    // Every copy keeps its network number, the one to this network too.
    assert_eq!(
        started.receive(&notification(9), BROADCAST).await,
        [
            unconfirmed(To::RemoteBroadcast(THIS_NETWORK), 1),
            unconfirmed(To::Remote(THIS_NETWORK, PEER_A.to_vec()), 2),
            remote_copy(),
        ]
    );
    started.stop().await;
}

/// A registered Network Port's configured number is the server's whatever
/// it hears: announcements of another number, flagged configured or not,
/// change neither the port nor the routes, and the server asks nothing.
#[tokio::test(start_paused = true)]
async fn a_configured_port_number_is_untouched_and_asks_nothing() {
    let started = Started::new(database(Vec::new()), Some(THIS_NETWORK)).await;
    for flag in [0, 1] {
        for _ in 0..3 {
            started
                .hears(&number_is(REMOTE_NETWORK, flag), &STRANGER)
                .await;
        }
        tokio::time::sleep(PAST_THE_WINDOW + PAST_THE_CHECK).await;
        assert_eq!(started.asked(), Vec::<Vec<u8>>::new(), "flag {flag}");
        assert_eq!(started.port_number().await, (THIS_NETWORK, 3));
        assert_eq!(started.number(), Some(THIS_NETWORK));
    }
    assert_eq!(started.disagreements(), 0);
    started.stop().await;
}

/// Answers that name two numbers decide nothing, whatever their flags: the
/// server keeps what it held, none or a learned number, asks no router,
/// and counts the window.
#[tokio::test(start_paused = true)]
async fn answers_that_disagree_decide_nothing() {
    for port in [None, Some(0)] {
        let started = Started::new(database(Vec::new()), port).await;
        // The cue, then two answers in the window its question opened: a
        // learned one for this network and a configured one for another.
        started.hears(&number_is(THIS_NETWORK, 0), &ROUTER).await;
        assert_eq!(started.asked(), [WHAT_IS.to_vec()]);
        started.hears(&number_is(THIS_NETWORK, 0), &ROUTER).await;
        started
            .hears(&number_is(REMOTE_NETWORK, 1), &STRANGER)
            .await;
        tokio::time::sleep(PAST_THE_WINDOW + PAST_THE_CHECK).await;
        assert_eq!(started.number(), None, "port {port:?}");
        assert_eq!(started.disagreements(), 1);
        assert_eq!(started.asked(), Vec::<Vec<u8>>::new(), "no router check");
        started.stop().await;
    }

    // Against a number already learned: it stays.
    let started = Started::new(database(Vec::new()), None).await;
    assert_eq!(started.announce(THIS_NETWORK, 0).await, THIS_NETWORK);
    tokio::time::sleep(PAST_ANY_HOLD).await;
    started
        .hears(&number_is(REMOTE_NETWORK, 1), &STRANGER)
        .await;
    assert_eq!(started.asked(), [WHAT_IS.to_vec()]);
    started
        .hears(&number_is(REMOTE_NETWORK, 1), &STRANGER)
        .await;
    started.hears(&number_is(THIS_NETWORK, 0), &ROUTER).await;
    tokio::time::sleep(PAST_THE_WINDOW + PAST_THE_CHECK).await;
    assert_eq!(started.number(), Some(THIS_NETWORK));
    assert_eq!(started.disagreements(), 1);
    started.stop().await;
}

/// The forgery of #2839: a station announces the number of a network the
/// server reaches through a router, flagged configured, and answers the
/// server's question too. The router check refuses the number, because a
/// router on the link routes there, so a recipient on that network keeps
/// its routed copy and is never taken for a station on this link.
#[tokio::test(start_paused = true)]
async fn a_forged_number_never_turns_routed_recipients_into_local_ones() {
    let started = Started::new(database(vec![numbered_recipients()]), None).await;
    let routed = [
        unconfirmed(To::RemoteBroadcast(THIS_NETWORK), 1),
        unconfirmed(To::Remote(THIS_NETWORK, PEER_A.to_vec()), 2),
        remote_copy(),
    ];
    assert_eq!(started.receive(&notification(9), BROADCAST).await, routed);
    started.sent.take();

    started
        .hears(&number_is(REMOTE_NETWORK, 1), &STRANGER)
        .await;
    assert_eq!(started.asked(), [WHAT_IS.to_vec()]);
    started
        .hears(&number_is(REMOTE_NETWORK, 1), &STRANGER)
        .await;
    tokio::time::sleep(PAST_THE_WINDOW).await;
    assert_eq!(started.number(), None, "the check comes first");
    assert_eq!(started.asked(), [router_query(REMOTE_NETWORK)]);
    started
        .hears(&i_am_router_to(REMOTE_NETWORK), &ROUTER)
        .await;
    tokio::time::sleep(PAST_THE_CHECK).await;
    assert_eq!(started.number(), None, "a router routes there");
    assert_eq!(started.disagreements(), 1);
    assert_eq!(started.receive(&notification(9), BROADCAST).await, routed);
    started.stop().await;
}

/// The same forgery against a number the server had learned honestly: the
/// learned number stays, and so do the routes.
#[tokio::test(start_paused = true)]
async fn a_forged_number_never_replaces_a_learned_one_a_router_contradicts() {
    let started = Started::new(database(vec![numbered_recipients()]), None).await;
    assert_eq!(started.announce(THIS_NETWORK, 0).await, THIS_NETWORK);
    let local = [unconfirmed(To::Local(PEER_A.to_vec()), 2), remote_copy()];
    assert_eq!(
        started.receive(&notification(9), Reception::UNICAST).await,
        local
    );
    started.sent.take();
    tokio::time::sleep(PAST_ANY_HOLD).await;

    started
        .hears(&number_is(REMOTE_NETWORK, 1), &STRANGER)
        .await;
    assert_eq!(started.asked(), [WHAT_IS.to_vec()]);
    started
        .hears(&number_is(REMOTE_NETWORK, 1), &STRANGER)
        .await;
    tokio::time::sleep(PAST_THE_WINDOW).await;
    assert_eq!(started.asked(), [router_query(REMOTE_NETWORK)]);
    started
        .hears(&i_am_router_to(REMOTE_NETWORK), &ROUTER)
        .await;
    tokio::time::sleep(PAST_THE_CHECK).await;
    assert_eq!(started.number(), Some(THIS_NETWORK));
    assert_eq!(started.disagreements(), 1);
    assert_eq!(
        started.receive(&notification(9), Reception::UNICAST).await,
        local
    );
    started.stop().await;
}

/// An honest number is taken one window and one router check after the
/// question: the router announces it, the server asks, the router answers,
/// and no router answers that it routes to the link's own network.
#[tokio::test(start_paused = true)]
async fn an_honest_number_is_taken_after_the_window_and_the_check() {
    let started = Started::new(database(Vec::new()), Some(0)).await;
    started.hears(&number_is(THIS_NETWORK, 1), &ROUTER).await;
    assert_eq!(started.asked(), [WHAT_IS.to_vec()]);
    started.hears(&number_is(THIS_NETWORK, 1), &ROUTER).await;
    tokio::time::sleep(PAST_THE_WINDOW).await;
    assert_eq!(started.number(), None, "checking first");
    assert_eq!(started.asked(), [router_query(THIS_NETWORK)]);
    // A router announcing another network is no answer for this one.
    started
        .hears(&i_am_router_to(REMOTE_NETWORK), &ROUTER)
        .await;
    tokio::time::sleep(PAST_THE_CHECK).await;
    assert_eq!(started.number(), Some(THIS_NETWORK));
    assert_eq!(started.port_number().await, (THIS_NETWORK, 2));
    assert_eq!(started.disagreements(), 0);
    started.stop().await;
}

/// The router check listens three seconds at least, however short the
/// server's own timeout (it may be a millisecond): a router's answer 700 ms
/// after the query still refuses the number of a server whose timeout is
/// 500 ms.
#[tokio::test(start_paused = true)]
async fn a_short_timeout_never_shortens_the_router_check() {
    let config = ServerConfig {
        cov_retry_timeout_ms: 500,
        ..ServerConfig::default()
    };
    let started = Started::with(database(Vec::new()), None, config).await;
    started
        .hears(&number_is(REMOTE_NETWORK, 1), &STRANGER)
        .await;
    assert_eq!(started.asked(), [WHAT_IS.to_vec()]);
    started
        .hears(&number_is(REMOTE_NETWORK, 1), &STRANGER)
        .await;
    tokio::time::sleep(PAST_THE_WINDOW).await;
    assert_eq!(started.asked(), [router_query(REMOTE_NETWORK)]);
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert_eq!(started.number(), None, "still listening");
    started
        .hears(&i_am_router_to(REMOTE_NETWORK), &ROUTER)
        .await;
    tokio::time::sleep(PAST_THE_CHECK).await;
    assert_eq!(started.number(), None, "a router routes there");
    assert_eq!(started.disagreements(), 1);
    started.stop().await;
}
