//! The accepting side's idle bound against long initiator heartbeat periods
//! (#2133), on tokio's paused clock with the default configuration.
//!
//! Annex AB.6.3 caps a fixed heartbeat timeout at 300 seconds and makes a
//! configurable one support up to at least that, so an initiator that only
//! sends Heartbeat-Request at that pace must keep its link. A silent link
//! closes at the bound, and a socket that never sends Connect-Request is held
//! only for the connect wait.
//!
//! Our own writes are no proof of life (#2954): a peer that takes them and
//! sends nothing is dropped at the bound. One we keep sending to, which
//! therefore never probes, keeps its link by answering either probe of the
//! pair we send it at half the bound: the Heartbeat-Request or the
//! WebSocket Ping.
use super::super::direct_accept_tests::TestCa;
use super::*;
use crate::sc::direct_membership::{Claim, DirectMembership, DirectRole, Membership};
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};

/// Frames fed by the test; `None` from the channel ends the stream.
struct Feed(mpsc::UnboundedReceiver<DirectFrame>);
impl DirectWsRead for Feed {
    async fn next_frame(&mut self) -> Option<Result<DirectFrame, String>> {
        self.0.recv().await.map(Ok)
    }
}

/// What the loop wrote: the function of every data frame, and for each
/// Heartbeat-Request and each Ping the second it went out at (counted from
/// the link's start on the paused clock) with its message ID or payload.
#[derive(Default)]
struct Wrote {
    sent: Vec<ScFunction>,
    probes: Vec<(u64, u16)>,
    pings: Vec<(u64, Vec<u8>)>,
    /// Set by a test to make every Ping write fail.
    fail_pings: bool,
}
struct Sink(Arc<std::sync::Mutex<Wrote>>, tokio::time::Instant);
impl DirectWs for Sink {
    type Read = Feed;
    async fn send_data(&mut self, data: &[u8]) -> Result<(), ()> {
        let message = decode_sc_message(&Bytes::copy_from_slice(data)).unwrap();
        let mut wrote = self.0.lock().unwrap();
        if message.function == ScFunction::HeartbeatRequest {
            let at = self.1.elapsed().as_secs();
            wrote.probes.push((at, message.message_id));
        }
        wrote.sent.push(message.function);
        Ok(())
    }
    async fn send_ping(&mut self, payload: &[u8]) -> Result<(), ()> {
        let at = self.1.elapsed().as_secs();
        let mut wrote = self.0.lock().unwrap();
        wrote.pings.push((at, payload.to_vec()));
        if wrote.fail_pings { Err(()) } else { Ok(()) }
    }
    async fn send_close(&mut self, _status: Option<u16>) -> Result<(), ()> {
        Ok(())
    }
}

fn default_config() -> DirectAcceptConfig {
    let ca = TestCa::generate();
    DirectAcceptConfig::new(
        "127.0.0.1:0".parse().unwrap(),
        [2; 6],
        [2; 16],
        ca.node_config(vec!["localhost".into()]),
    )
}

struct Link {
    member: Arc<Membership>,
    frames: UnboundedSender<DirectFrame>,
    wrote: Arc<std::sync::Mutex<Wrote>>,
    started: tokio::time::Instant,
    /// Our side's writer onto the link (the loop's `Event::Write` arm).
    response: crate::port::DirectResponse,
    task: tokio::task::JoinHandle<()>,
}

impl Link {
    /// An established accepted link served by the production loop.
    fn start() -> Self {
        let registry = Arc::new(DirectMembership::default());
        let member = registry
            .reserve(
                Claim::unverified([1; 16], [1; 6]),
                [2; 16],
                [2; 6],
                DirectRole::Accepted,
                1,
            )
            .unwrap()
            .commit_with_limits((1476, 1476), Duration::from_secs(10));
        let (frames, feed) = unbounded_channel();
        let wrote = Arc::new(std::sync::Mutex::new(Wrote::default()));
        let started = tokio::time::Instant::now();
        let config = default_config();
        let sink = Sink(wrote.clone(), started);
        let owner = member.clone();
        let identity = crate::port::DirectScIdentity::verified([3; 32], owner.generation);
        let response = crate::port::DirectResponse::new(&owner, identity);
        let writer = response.clone();
        let task = tokio::spawn(async move {
            let mut responses = owner.take_writes();
            let _retire = RetireMember(&owner);
            let (tx, _rx) = mpsc::channel(4);
            let admission = Arc::new(ScNpduAdmission::new(ScNpduAdmissionPolicy::default()));
            let warnings = DirectWarnings::default();
            let (mut sink, mut feed) = (sink, Feed(feed));
            serve_npdu_loop(
                &mut sink,
                &mut feed,
                &config,
                AdmittedDirectPeer {
                    address: "127.0.0.1:1".parse().unwrap(),
                    member: &owner,
                    provenance: crate::port::TransportProvenance::verified_direct_peer(
                        identity,
                        Default::default(),
                    ),
                    response,
                    warnings: &warnings,
                    shutdown: watch::channel(false).1,
                },
                &tx,
                &admission,
                &mut responses,
            )
            .await;
        });
        Self {
            member,
            frames,
            wrote,
            started,
            response: writer,
            task,
        }
    }

    /// Sends one Heartbeat-Request and waits for the loop's ACK.
    async fn heartbeat(&self, message_id: u16) {
        let before = self.sent().len();
        let wire =
            crate::sc::direct_membership::bare_control(ScFunction::HeartbeatRequest, message_id);
        self.frames
            .send(DirectFrame::Binary(Bytes::from(wire.to_vec())))
            .unwrap();
        while self.sent().len() == before {
            assert!(
                !self.task.is_finished(),
                "link closed before heartbeat {message_id}"
            );
            tokio::task::yield_now().await;
        }
        assert_eq!(self.sent().last(), Some(&ScFunction::HeartbeatAck));
    }

    /// Lets the loop run at the current paused instant.
    async fn settle() {
        for _ in 0..16 {
            tokio::task::yield_now().await;
        }
    }

    fn sent(&self) -> Vec<ScFunction> {
        self.wrote.lock().unwrap().sent.clone()
    }

    /// The seconds at which Heartbeat-Requests went out.
    fn probe_times(&self) -> Vec<u64> {
        let wrote = self.wrote.lock().unwrap();
        wrote.probes.iter().map(|(at, _)| *at).collect()
    }

    /// Each Heartbeat-Request went out with a Ping carrying its message ID.
    fn assert_probes_are_pairs(&self) {
        let wrote = self.wrote.lock().unwrap();
        let pings: Vec<_> = wrote
            .probes
            .iter()
            .map(|(at, id)| (*at, id.to_be_bytes().to_vec()))
            .collect();
        assert_eq!(wrote.pings, pings);
    }

    fn open(&self) -> bool {
        !self.task.is_finished() && self.member.is_current()
    }
}

/// Keeps a link open across `periods` heartbeats sent `period` apart.
async fn survives(period: Duration, periods: u16) {
    let link = Link::start();
    Link::settle().await;
    for id in 1..=periods {
        tokio::time::advance(period).await;
        Link::settle().await;
        assert!(link.open(), "dropped before heartbeat {id} at {period:?}");
        link.heartbeat(id).await;
    }
    assert!(link.open());
}

#[tokio::test(start_paused = true)]
async fn initiator_heartbeating_every_120_seconds_keeps_the_link() {
    survives(Duration::from_secs(120), 5).await;
}

#[tokio::test(start_paused = true)]
async fn initiator_at_the_longest_fixed_heartbeat_keeps_the_link() {
    survives(Duration::from_secs(300), 3).await;
}

/// What the peer sends back; it never sends anything else.
#[derive(Clone, Copy, PartialEq)]
enum Answer {
    Nothing,
    /// The ACK to each Heartbeat-Request, and no Pong.
    Heartbeat,
    /// The Pong to each Ping, and no ACK.
    Pong,
    /// A Pong every 10 s, whether or not a Ping came.
    PongStream,
}

/// Runs the link up to second `until` (from its start) on the paused clock
/// in 10 s steps, writing to the peer at the seconds `write` picks while
/// the link is open, with the peer answering as `answer` says.
async fn drive(link: &Link, until: u64, write: impl Fn(u64) -> bool, answer: Answer) {
    let scope = crate::port::DirectResponseScope::default();
    let mut answered = link.wrote.lock().unwrap().probes.len();
    while link.started.elapsed().as_secs() < until {
        tokio::time::advance(Duration::from_secs(10)).await;
        Link::settle().await;
        if !link.open() {
            return;
        }
        if write(link.started.elapsed().as_secs()) {
            link.response.send(&[1, 0], &scope).await.unwrap();
        }
        let probes = link.wrote.lock().unwrap().probes.clone();
        let mut frames = Vec::new();
        match answer {
            Answer::Nothing => {}
            Answer::Heartbeat => frames.extend(probes[answered..].iter().map(|(_, id)| {
                let ack = crate::sc::direct_membership::bare_control(ScFunction::HeartbeatAck, *id);
                DirectFrame::Binary(Bytes::from(ack.to_vec()))
            })),
            Answer::Pong => frames.extend(probes[answered..].iter().map(|_| DirectFrame::Pong)),
            Answer::PongStream => frames.push(DirectFrame::Pong),
        }
        for frame in frames {
            link.frames.send(frame).unwrap();
        }
        Link::settle().await;
        answered = probes.len();
    }
}

fn every_100_s(second: u64) -> bool {
    second.is_multiple_of(100)
}

/// Open one millisecond before second 360 and closed at it.
async fn assert_dropped_at_the_first_bound(link: Link) -> Link {
    assert!(link.open(), "dropped before the idle bound");
    let left = Duration::from_secs(360) - link.started.elapsed();
    tokio::time::advance(left - Duration::from_millis(1)).await;
    Link::settle().await;
    assert!(link.open(), "dropped before the idle bound");
    tokio::time::advance(Duration::from_millis(1)).await;
    Link::settle().await;
    assert!(!link.open(), "kept past the idle bound");
    link
}

/// The #2954 liveness bound: our writes reach a peer's socket whether or
/// not anything is behind it, so they must not hold the link. The peer is
/// asked once, at half the bound, and dropped at the bound when it answers
/// neither probe.
#[tokio::test(start_paused = true)]
async fn a_peer_that_takes_our_writes_but_answers_neither_probe_is_dropped_at_the_idle_bound() {
    let link = Link::start();
    Link::settle().await;
    drive(&link, 350, every_100_s, Answer::Nothing).await;
    let link = assert_dropped_at_the_first_bound(link).await;
    assert!(!link.member.is_current());
    use ScFunction::{EncapsulatedNpdu as Npdu, HeartbeatRequest as Probe};
    assert_eq!(
        link.sent(),
        [Npdu, Probe, Npdu, Npdu],
        "writes at 100, 200 and 300 s, and one probe"
    );
    assert_eq!(link.probe_times(), [180]);
    link.assert_probes_are_pairs();
}

/// When the probe pair goes out: at half the bound after a write before
/// then, and with the first write when that comes later. Never earlier,
/// and never to a peer nothing was written to.
#[tokio::test(start_paused = true)]
async fn the_probe_pair_goes_out_at_half_the_bound_or_at_the_first_write_after_it() {
    let early = Link::start();
    Link::settle().await;
    drive(&early, 170, |second| second == 10, Answer::Nothing).await;
    assert_eq!(early.sent(), [ScFunction::EncapsulatedNpdu]);
    assert!(early.wrote.lock().unwrap().pings.is_empty());
    drive(&early, 350, |_| false, Answer::Nothing).await;
    assert_eq!(early.probe_times(), [180]);
    early.assert_probes_are_pairs();

    let late = Link::start();
    Link::settle().await;
    drive(&late, 350, |second| second == 250, Answer::Nothing).await;
    assert_eq!(late.probe_times(), [250]);
    late.assert_probes_are_pairs();
}

/// An initiator restarts its heartbeat timer on every BVLC message it
/// receives, so one we keep sending to never probes. It keeps its link by
/// answering our Heartbeat-Requests, and loses it once it stops.
#[tokio::test(start_paused = true)]
async fn a_peer_that_only_answers_our_heartbeats_keeps_the_link() {
    let link = Link::start();
    Link::settle().await;
    drive(&link, 1500, every_100_s, Answer::Heartbeat).await;
    assert!(link.open(), "dropped although it answered every probe");
    // Each answer restarts the bound; the next pair follows the next write.
    assert_eq!(link.probe_times()[..4], [180, 360, 540, 720]);
    link.assert_probes_are_pairs();
    drive(&link, 1900, every_100_s, Answer::Nothing).await;
    assert!(!link.open(), "kept after it stopped answering");
}

/// Annex AB obliges no initiating peer to answer a Heartbeat-Request, but
/// every WebSocket endpoint answers a Ping. A peer that ignores the request
/// and only returns the Pong keeps its link over several bounds.
#[tokio::test(start_paused = true)]
async fn a_peer_that_ignores_the_heartbeat_but_answers_the_ping_keeps_the_link() {
    let link = Link::start();
    Link::settle().await;
    drive(&link, 1500, every_100_s, Answer::Pong).await;
    assert!(link.open(), "dropped although it answered every Ping");
    assert_eq!(link.probe_times()[..4], [180, 360, 540, 720]);
    link.assert_probes_are_pairs();
    drive(&link, 1900, every_100_s, Answer::Nothing).await;
    assert!(!link.open(), "kept after it stopped answering");
}

/// A Pong counts only while a probe pair is outstanding. A stream of them
/// to a link nothing was written to, so with no Ping to answer, restarts
/// nothing.
#[tokio::test(start_paused = true)]
async fn pongs_nobody_asked_for_do_not_restart_the_bound() {
    let quiet = Link::start();
    Link::settle().await;
    drive(&quiet, 350, |_| false, Answer::PongStream).await;
    let quiet = assert_dropped_at_the_first_bound(quiet).await;
    assert!(quiet.sent().is_empty());
}

/// The same stream to a link we write to: the Pongs before the pair went
/// out count for nothing (the first pair still goes out at 180 s, and a
/// counted Pong would have moved it), and each one after a pair restarts
/// the bound once, as a BVLC frame would.
#[tokio::test(start_paused = true)]
async fn a_pong_stream_counts_once_per_probe_pair() {
    let link = Link::start();
    Link::settle().await;
    drive(&link, 1500, every_100_s, Answer::PongStream).await;
    assert!(link.open());
    assert_eq!(link.probe_times()[..4], [180, 360, 540, 720]);
}

/// The answer clears the write it answered: with nothing written after
/// it, no second pair goes out, and the bound runs from the answer.
#[tokio::test(start_paused = true)]
async fn an_answered_probe_is_not_repeated_until_the_next_write() {
    let link = Link::start();
    Link::settle().await;
    drive(&link, 530, |second| second == 10, Answer::Pong).await;
    assert!(link.open(), "the Pong at 180 s restarted the bound");
    assert_eq!(link.probe_times(), [180]);
    drive(&link, 540, |_| false, Answer::Nothing).await;
    assert!(!link.open(), "kept past the bound that began at the Pong");
}

/// A probe that cannot be written ends the connection at once: a partly
/// written frame is never followed by another.
#[tokio::test(start_paused = true)]
async fn a_failed_probe_write_ends_the_connection() {
    let link = Link::start();
    Link::settle().await;
    link.wrote.lock().unwrap().fail_pings = true;
    drive(&link, 170, |second| second == 10, Answer::Nothing).await;
    assert!(link.open());
    drive(&link, 180, |_| false, Answer::Nothing).await;
    assert!(!link.open(), "kept after its probe write failed");
    assert!(!link.member.is_current());
}

#[tokio::test(start_paused = true)]
async fn a_silent_link_still_closes_at_the_idle_bound() {
    let link = Link::start();
    Link::settle().await;
    link.heartbeat(1).await;
    // The bound restarts at the last inbound frame.
    tokio::time::advance(DIRECT_ACCEPT_IDLE_TIMEOUT - Duration::from_millis(1)).await;
    Link::settle().await;
    assert!(link.open(), "closed before the idle bound");
    tokio::time::advance(Duration::from_millis(1)).await;
    Link::settle().await;
    assert!(!link.open(), "a silent link outlived the idle bound");
    assert_eq!(
        link.sent(),
        [ScFunction::HeartbeatAck],
        "a peer we never wrote to is left to its own probing"
    );
    assert!(link.wrote.lock().unwrap().pings.is_empty());
    link.task.await.unwrap();
    assert!(!link.member.is_current());
}

/// The handshake keeps its own connect wait; the long idle bound never
/// applies before Connect-Request arrives.
#[tokio::test(start_paused = true)]
async fn a_socket_that_never_sends_connect_request_is_closed_at_the_connect_wait() {
    let config = default_config();
    let (_frames, feed) = unbounded_channel();
    let sent = Arc::new(std::sync::Mutex::new(Wrote::default()));
    let membership = Arc::new(DirectMembership::default());
    let warnings = DirectWarnings::default();
    let started = tokio::time::Instant::now();
    let (mut sink, mut feed) = (Sink(sent.clone(), started), Feed(feed));
    let outcome = super::super::serve_handshake(
        &mut sink,
        &mut feed,
        &config,
        crate::sc::direct_membership::DirectSession::for_tests("127.0.0.1:1".parse().unwrap()),
        (&membership, &Default::default()),
        &warnings,
    )
    .await;
    assert!(outcome.is_none());
    assert_eq!(
        started.elapsed(),
        Duration::from_millis(super::super::DIRECT_ACCEPT_DEFAULT_CONNECT_TIMEOUT_MS)
    );
    assert!(sent.lock().unwrap().sent.is_empty());
}

/// Over real sockets: a pending peer frees its slot after the connect wait
/// even though the idle bound is the long default.
#[tokio::test]
async fn a_pending_socket_frees_its_slot_without_waiting_for_the_idle_bound() {
    let ca = TestCa::generate();
    let config = DirectAcceptConfig::new(
        "127.0.0.1:0".parse().unwrap(),
        [0xAA; 6],
        [9; 16],
        ca.node_config(vec!["localhost".into(), "127.0.0.1".into()]),
    )
    .with_connect_timeout(Duration::from_millis(200));
    let (mut listener, _rx) = DirectListener::start(config).await.unwrap();
    let url = format!(
        "wss://localhost:{}/.bacnet/sc",
        listener.local_addr().port()
    );
    let _ws = tokio::time::timeout(
        Duration::from_secs(5),
        crate::sc_tls::TlsWebSocket::connect_direct(&url, ca.node_config(vec!["node".into()])),
    )
    .await
    .expect("direct dial timed out")
    .expect("direct dial must succeed");
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while listener.active_connections() != 0 {
        assert!(
            tokio::time::Instant::now() < deadline,
            "a pending socket outlived the connect wait"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    listener.stop().await;
}

#[tokio::test]
async fn start_rejects_zero_or_oversized_timeouts_before_binding() {
    let day = Duration::from_secs(24 * 60 * 60);
    for timeout in [Duration::ZERO, day + Duration::from_nanos(1), Duration::MAX] {
        let config = default_config().with_idle_timeout(timeout);
        assert!(
            DirectListener::start(config).await.is_err(),
            "idle {timeout:?} must be rejected"
        );
    }
    let five_minutes = Duration::from_secs(300);
    for timeout in [
        Duration::ZERO,
        five_minutes + Duration::from_nanos(1),
        Duration::MAX,
    ] {
        let config = default_config().with_connect_timeout(timeout);
        assert!(
            DirectListener::start(config).await.is_err(),
            "connect {timeout:?} must be rejected"
        );
    }
    // The caps themselves are accepted.
    let config = default_config()
        .with_idle_timeout(day)
        .with_connect_timeout(five_minutes);
    let (mut listener, _rx) = DirectListener::start(config).await.unwrap();
    listener.stop().await;
    // Short values stay a deliberate local choice.
    let config = default_config().with_idle_timeout(Duration::from_millis(1));
    let (mut listener, _rx) = DirectListener::start(config).await.unwrap();
    listener.stop().await;
}
