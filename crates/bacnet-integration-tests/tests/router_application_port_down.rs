//! A `BACnetClient` on a `BACnetRouter`'s own application entity, when the
//! sender of one of the router's ports has ended while the router runs
//! (#2875). A request toward that port's network ends at once with a
//! transport error that names it, not as if the client's side had closed;
//! nothing is sent to the port again; and the other port works.
//!
//! Network 1 holds a `BACnetServer`, and so does network 2, whose link
//! panics on its next send once the test says so.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use bacnet_client::client::outcome::{self, FailureCause, Outcome, RequestRecord};
use bacnet_client::client::{
    BACnetClient, Broadcast, ManagedCovSubscriptionEvent, ManagedCovSubscriptionOptions, Station,
};
use bacnet_network::router::{
    BACnetRouter, OriginateFailure, RouterApplicationPort, RouterOptions, RouterPort,
};
use bacnet_objects::analog::AnalogInputObject;
use bacnet_objects::database::ObjectDatabase;
use bacnet_objects::device::{DeviceConfig, DeviceObject};
use bacnet_server::server::BACnetServer;
use bacnet_test_support::{bounded, wait_until};
use bacnet_transport::loopback::LoopbackTransport;
use bacnet_transport::test_transport::{SendMode, TestTransport};
use bacnet_types::enums::{EngineeringUnits, ObjectType, PropertyIdentifier};
use bacnet_types::error::Error;
use bacnet_types::primitives::ObjectIdentifier;
use tokio::sync::mpsc;

const STATION: u8 = 5;
/// A MAC on either network at which nothing answers.
const NOBODY: u8 = 6;
const APDU_TIMEOUT: Duration = Duration::from_secs(1);
const DOWN: OriginateFailure = OriginateFailure::PortDown { network: 2 };

struct Site {
    router: BACnetRouter,
    client: Arc<BACnetClient<RouterApplicationPort>>,
    records: mpsc::Receiver<RequestRecord>,
    /// Network 2's link panics on its next send.
    panics: Arc<AtomicBool>,
    _servers: [BACnetServer<LoopbackTransport>; 2],
}

fn supply_air() -> ObjectIdentifier {
    ObjectIdentifier::new(ObjectType::ANALOG_INPUT, 3).unwrap()
}

async fn server(transport: LoopbackTransport, instance: u32) -> BACnetServer<LoopbackTransport> {
    let identity = bacnet_objects::DeviceIdentity::new(instance, 0).unwrap();
    let mut db = ObjectDatabase::new();
    db.add(Box::new(
        DeviceObject::new(DeviceConfig {
            identity: identity.clone().with_name("Air handler"),
            ..DeviceConfig::default()
        })
        .unwrap(),
    ))
    .unwrap();
    db.add(Box::new(
        AnalogInputObject::new(3, "Supply Air Temp", EngineeringUnits::DEGREES_CELSIUS).unwrap(),
    ))
    .unwrap();
    BACnetServer::generic_builder()
        .device(identity)
        .database(db)
        .transport(transport)
        .build()
        .await
        .unwrap()
}

async fn site() -> Site {
    let panics = Arc::new(AtomicBool::new(false));
    let (near, first) = LoopbackTransport::pair(vec![1], vec![STATION]);
    let (far, second) = LoopbackTransport::pair(vec![2], vec![STATION]);
    let link = |link: LoopbackTransport, panics: Arc<AtomicBool>| {
        TestTransport::builder()
            .inner(link)
            .unicast(SendMode::Forward)
            .broadcast(SendMode::Forward)
            .on_send(move |_| {
                assert!(!panics.load(Ordering::SeqCst), "the test's link panics");
                async { Ok(()) }
            })
            .build()
    };
    let started = BACnetRouter::start(
        vec![
            RouterPort::new(link(near, Arc::default()), 1),
            RouterPort::new(link(far, panics.clone()), 2),
        ],
        RouterOptions::new(),
    )
    .await
    .unwrap();
    let servers = [server(first, 101).await, server(second, 102).await];
    let (router, port, _controls) = started.into_application_port();
    let (sink, records) = outcome::channel(64);
    let client = BACnetClient::generic_builder()
        .transport(port)
        .apdu_timeout_ms(APDU_TIMEOUT.as_millis() as u64)
        .apdu_retries(2)
        .request_records(Arc::new(sink))
        .build()
        .await
        .unwrap();
    Site {
        router,
        client: Arc::new(client),
        records,
        panics,
        _servers: servers,
    }
}

impl Site {
    async fn read(&self, network: u16, station: u8) -> Result<(), Error> {
        let to = Station::routed(&[0xEE], network, &[station]);
        let name = PropertyIdentifier::OBJECT_NAME;
        let read = self.client.read_property(&to, supply_air(), name, None);
        read.await.map(drop)
    }

    /// End the sender of network 2's port, and wait until the router
    /// refuses a send there for it.
    async fn kill_port(&self) {
        self.panics.store(true, Ordering::SeqCst);
        wait_until("network 2's port to be down", async || {
            let who_is = self.client.who_is(Broadcast::Network(2), None).await;
            who_is.is_err_and(|error| is_down(&error))
        })
        .await;
    }

    fn last_outcome(&mut self) -> Outcome {
        let mut last = None;
        while let Ok(record) = self.records.try_recv() {
            last = Some(record.outcome);
        }
        last.expect("a record")
    }

    async fn stop(mut self) {
        self.client.stop().await.unwrap();
        self.router.stop().await.unwrap_err();
    }
}

/// The transport error of a port that is down, naming its network.
fn is_down(error: &Error) -> bool {
    OriginateFailure::from_error(error) == Some(DOWN) && error.to_string().contains("network 2")
}

/// A read toward the dead port ends at once, sent once and never again; one
/// toward the other port is answered. A global Who-Is reports the dead port
/// and still finds the device on the other.
#[tokio::test(start_paused = true)]
async fn a_request_to_a_dead_port_ends_at_once_and_the_other_port_answers() {
    let mut site = site().await;
    site.read(2, STATION).await.unwrap();
    site.kill_port().await;

    let refused = site.router.counters().refused;
    let begun = tokio::time::Instant::now();
    let error = site.read(2, STATION).await.unwrap_err();
    assert!(is_down(&error), "{error:?}");
    assert!(begun.elapsed() < APDU_TIMEOUT, "no retry was waited for");
    assert_eq!(site.router.counters().refused, refused + 1, "sent once");
    assert_eq!(site.last_outcome(), Outcome::NotSent, "the link refused it");

    site.read(1, STATION).await.unwrap();
    let error = site.client.who_is(Broadcast::Global, None).await;
    assert!(is_down(&error.unwrap_err()));
    wait_until("the I-Am from network 1", async || {
        site.client.get_device(101).await.unwrap().is_some()
    })
    .await;
    site.stop().await;
}

/// A port that dies under a request: its retry fails as the port's, the
/// request's end, with no more retries. It isn't cut off by a stop, which a
/// closed state would say.
#[tokio::test(start_paused = true)]
async fn a_retry_into_a_dead_port_ends_the_request() {
    let mut site = site().await;
    let waiting = tokio::spawn({
        let client = Arc::clone(&site.client);
        let to = Station::routed(&[0xEE], 2, &[NOBODY]);
        let name = PropertyIdentifier::OBJECT_NAME;
        async move { client.read_property(&to, supply_air(), name, None).await }
    });
    let originated = site.router.counters().originated;
    wait_until("the first attempt to leave", async || {
        site.router.counters().originated > originated
    })
    .await;
    site.kill_port().await;
    assert!(!waiting.is_finished(), "still waiting for its answer");
    while site.records.try_recv().is_ok() {}
    let refused = site.router.counters().refused;

    let error = bounded(waiting).await.unwrap().unwrap_err();
    assert!(is_down(&error), "{error:?}");
    assert_eq!(site.router.counters().refused, refused + 1, "one retry");
    let link = Outcome::Failed {
        cause: FailureCause::Link,
    };
    assert_eq!(site.last_outcome(), link);
    site.stop().await;
}

/// A managed COV subscription at a device on the dead port's network: its
/// renewal fails with the port named, and the helper stops instead of
/// renewing into the port for ever.
#[tokio::test(start_paused = true)]
async fn a_renewal_into_a_dead_port_ends_the_subscription() {
    const LIFETIME: u32 = 60;
    let site = site().await;
    let options =
        ManagedCovSubscriptionOptions::default().with_renewal_margin(Duration::from_secs(10));
    let to = Station::routed(&[0xEE], 2, &[STATION]);
    let subscription = Arc::clone(&site.client)
        .manage_cov_subscription(&to, 9, supply_air(), false, LIFETIME, options)
        .await
        .unwrap();
    site.kill_port().await;
    let refused = site.router.counters().refused;

    tokio::time::sleep(Duration::from_secs(u64::from(LIFETIME))).await;
    let Some(ManagedCovSubscriptionEvent::RenewalFailed { error }) = subscription.last_event()
    else {
        panic!("{:?}", subscription.last_event());
    };
    assert!(error.contains("port on network 2 is down"), "{error}");
    assert!(subscription.is_finished());
    assert_eq!(site.router.counters().refused, refused + 1);
    tokio::time::sleep(Duration::from_secs(10 * u64::from(LIFETIME))).await;
    assert_eq!(site.router.counters().refused, refused + 1, "none after it");
    drop(subscription);
    site.stop().await;
}
