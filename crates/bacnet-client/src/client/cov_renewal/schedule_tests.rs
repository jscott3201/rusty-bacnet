//! When a managed subscription renews (#3241), on a paused clock: what the
//! notifications say of the time that is left moves the next renewal, but
//! never one that came before the last renewal was answered.

use super::super::cov_renewal_tests::{
    analog_object, receive_local_subscribe_cov, send_local_simple_ack,
    send_unconfirmed_cov_notification,
};
use super::*;
use bacnet_transport::loopback::LoopbackTransport;
use bacnet_transport::port::{ReceivedNpdu, TransportPort};

const CLIENT: [u8; 1] = [0x31];
const PEER: [u8; 1] = [0x32];
const PROCESS: u32 = 7;
/// The lifetime that each test asks for, and the margin.
pub(super) const LIFETIME: u32 = 300;
const MARGIN: u64 = 60;

/// A device that is asked for one subscription, and the client's end of it.
pub(super) struct Bench {
    client: Arc<BACnetClient<LoopbackTransport>>,
    peer: LoopbackTransport,
    asked: mpsc::Receiver<ReceivedNpdu>,
    /// When it answered last.
    answered: TokioInstant,
}

impl Bench {
    pub(super) async fn new() -> Self {
        let (transport, mut peer) = LoopbackTransport::pair(CLIENT.to_vec(), PEER.to_vec());
        let asked = peer.start().await.unwrap();
        let client = BACnetClient::generic_builder()
            .transport(transport)
            .apdu_timeout_ms(1000)
            .build()
            .await
            .unwrap();
        Self {
            client: Arc::new(client),
            peer,
            asked,
            answered: TokioInstant::now(),
        }
    }

    /// The subscription, with its first request answered at once.
    pub(super) async fn managed(
        &mut self,
        options: ManagedCovSubscriptionOptions,
    ) -> ManagedCovSubscription {
        let client = Arc::clone(&self.client);
        let start = tokio::spawn(async move {
            let (to, object) = (Station::local(&PEER), analog_object(1));
            client
                .manage_cov_subscription(&to, PROCESS, object, false, LIFETIME, options)
                .await
        });
        let first = self.request().await;
        self.answer(first).await;
        start.await.unwrap().unwrap()
    }

    /// The invoke ID of the next request, which comes within an hour.
    pub(super) async fn request(&mut self) -> u8 {
        let hour = Duration::from_secs(3_600);
        let received = timeout(hour, self.asked.recv()).await;
        let received = received.expect("a request comes").unwrap();
        let (forward, mut one) = mpsc::channel(1);
        forward.try_send(received).unwrap();
        receive_local_subscribe_cov(&mut one, &CLIENT).await.0
    }

    pub(super) async fn answer(&mut self, invoke_id: u8) {
        self.answered = TokioInstant::now();
        let service = ConfirmedServiceChoice::SUBSCRIBE_COV;
        send_local_simple_ack(&self.peer, &CLIENT, invoke_id, service).await;
    }

    /// A notification that says how much of the lifetime is left, in seconds.
    pub(super) async fn notify(&self, left: u32) {
        let object = analog_object(1);
        send_unconfirmed_cov_notification(&self.peer, &CLIENT, PROCESS, object, left).await;
    }

    /// Whether it was asked for nothing more.
    pub(super) fn is_idle(&mut self) -> bool {
        self.asked.try_recv().is_err()
    }

    /// The link's other end goes, and with that the client's receive side.
    pub(super) fn unplugged(self) -> Arc<BACnetClient<LoopbackTransport>> {
        self.client
    }

    /// Nothing holds the client any more.
    pub(super) async fn close(self) {
        let Ok(client) = Arc::try_unwrap(self.client) else {
            panic!("a managed subscription kept a client reference after its stop");
        };
        client.stop().await.unwrap();
        self.peer.stop().await.unwrap();
    }

    /// The time since its last answer.
    pub(super) fn since(&self) -> Duration {
        self.answered.elapsed()
    }
}

pub(super) fn options() -> ManagedCovSubscriptionOptions {
    ManagedCovSubscriptionOptions::default().with_renewal_margin(Duration::from_secs(MARGIN))
}

/// All that `events` has.
fn all(
    events: &mut broadcast::Receiver<ManagedCovSubscriptionEvent>,
) -> Vec<ManagedCovSubscriptionEvent> {
    std::iter::from_fn(|| events.try_recv().ok()).collect()
}

/// A notification tells what was left as its device sent it. One that came
/// while the renewal was out named the little that was left before that, so
/// the next renewal went at once: each lifetime had two. A listener hears of
/// it as it comes, not after the renewal.
#[tokio::test(start_paused = true)]
async fn a_notification_from_before_the_answer_brings_no_renewal_forward() {
    // Apart from the answer, and together with it.
    for apart in [true, false] {
        let mut bench = Bench::new().await;
        let managed = bench.managed(options()).await;
        let mut events = managed.events();
        for _ in 0..3 {
            let request = bench.request().await;
            assert_eq!(bench.since(), Duration::from_secs(240), "{apart}");
            bench.notify(MARGIN as u32).await;
            if apart {
                tokio::time::sleep(Duration::from_millis(500)).await;
                let heard = all(&mut events);
                let left = ManagedCovSubscriptionEvent::NotificationObserved {
                    time_remaining: MARGIN as u32,
                    renew_after: Duration::ZERO,
                };
                assert_eq!(heard.first(), Some(&left));
                assert_eq!(heard.len(), 2, "{heard:?}");
            }
            bench.answer(request).await;
            tokio::time::sleep(Duration::from_millis(1)).await;
            let last = all(&mut events).pop();
            let renewed = ManagedCovSubscriptionEvent::Renewed {
                requested_lifetime: LIFETIME,
                renew_after: Duration::from_secs(240),
            };
            assert_eq!(last, Some(renewed), "{apart}");
        }
        managed.stop().await;
    }
}

/// A device may keep a subscription for a shorter time than it was asked for,
/// and says so in the notification that follows its answer. That one counts,
/// also if it comes with the answer, in one go.
#[tokio::test(start_paused = true)]
async fn a_shorter_lifetime_that_comes_with_the_answer_counts() {
    let mut bench = Bench::new().await;
    let managed = bench.managed(options()).await;
    bench.notify(120).await;
    for _ in 0..3 {
        let request = bench.request().await;
        assert_eq!(bench.since(), Duration::from_secs(120 - MARGIN));
        bench.notify(MARGIN as u32).await;
        bench.answer(request).await;
        bench.notify(120).await;
    }
    managed.stop().await;
}

/// The first renewal goes at the time it was given, unless the margin has it
/// go sooner, and each later one a lifetime without the margin after the
/// last. A notification still moves it to an earlier time.
#[tokio::test(start_paused = true)]
async fn the_first_renewal_may_have_a_time_of_its_own() {
    let secs = Duration::from_secs;
    let later = secs(u64::from(LIFETIME) - MARGIN);
    for (after, first) in [(2, 2), (100, 100), (240, 240), (299, 240), (9_999, 240)] {
        let mut bench = Bench::new().await;
        let own = options().with_first_renewal_after(secs(after));
        let managed = bench.managed(own).await;
        for expected in [secs(first), later, later] {
            let request = bench.request().await;
            assert_eq!(bench.since(), expected, "{after}");
            bench.answer(request).await;
        }
        managed.stop().await;
    }
    let mut bench = Bench::new().await;
    let own = options().with_first_renewal_after(secs(100));
    let managed = bench.managed(own).await;
    bench.notify(MARGIN as u32 + 40).await;
    bench.request().await;
    assert_eq!(bench.since(), secs(40));
    managed.stop().await;
}
