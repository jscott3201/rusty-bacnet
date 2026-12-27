//! What a client says when the link contradicts the number the application
//! gave it (#3157): the number stays, and the log and the network reports
//! tell of it.
use super::asking::open_site_from;
use super::local_routes::{REMOTE_NETWORK, ROUTER, THIS_NETWORK};
use super::*;
use crate::client::{ClientConfig, ClientOptions, NetworkNumberSource};
use bacnet_network::layer::NetworkReport;
use bacnet_transport::warn_throttle::WARNING_INTERVAL;
use std::sync::{Arc, Mutex};
use tokio::time::{Duration, sleep};
use tracing::field::{Field, Visit};
use tracing::subscriber::Interest;
use tracing::{Event, Level, Metadata, Subscriber, span};

const CONFLICT: &str = "the link announces another network number than the one";

/// One logged conflict: its level, and how many announcements it counts.
type Logged = (Level, u64);

/// Takes the events that tell of a conflict, at any level, from the test's
/// thread, where the client's tasks run too. Each must name both numbers.
#[derive(Clone, Default)]
struct Conflicts(Arc<Mutex<Vec<Logged>>>);

impl Conflicts {
    /// Those logged since the last look.
    fn take(&self) -> Vec<Logged> {
        std::mem::take(&mut *self.0.lock().unwrap())
    }
}

#[derive(Default)]
struct Fields {
    message: String,
    occurrences: u64,
    given: u64,
    announced: u64,
}

impl Visit for Fields {
    fn record_u64(&mut self, field: &Field, value: u64) {
        match field.name() {
            "occurrences" => self.occurrences = value,
            "given" => self.given = value,
            "announced" => self.announced = value,
            _ => {}
        }
    }

    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        if field.name() == "message" {
            self.message = format!("{value:?}");
        }
    }
}

impl Subscriber for Conflicts {
    fn register_callsite(&self, _: &'static Metadata<'static>) -> Interest {
        Interest::sometimes()
    }
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        metadata.target().starts_with("bacnet_client")
    }
    fn new_span(&self, _: &span::Attributes<'_>) -> span::Id {
        span::Id::from_u64(1)
    }
    fn record(&self, _: &span::Id, _: &span::Record<'_>) {}
    fn record_follows_from(&self, _: &span::Id, _: &span::Id) {}
    fn event(&self, event: &Event<'_>) {
        let mut fields = Fields::default();
        event.record(&mut fields);
        if !fields.message.starts_with(CONFLICT) {
            return;
        }
        let numbers = (fields.given, fields.announced);
        assert_eq!(numbers, (THIS_NETWORK.into(), REMOTE_NETWORK.into()));
        let logged = (*event.metadata().level(), fields.occurrences);
        self.0.lock().unwrap().push(logged);
    }
    fn enter(&self, _: &span::Id) {}
    fn exit(&self, _: &span::Id) {}
}

/// A router that announces another number as configured is logged at debug,
/// as for a registered Network Port, with both numbers. A stream of such
/// announcements logs once an interval, each time with how many there were
/// since. Every one comes through the network reports, none changes the
/// number, and none is answered. An announcement of the given number is no
/// conflict, and neither is a learned one, which is no station's
/// configuration.
#[tokio::test(start_paused = true)]
async fn a_number_that_contradicts_the_given_one_is_logged_at_a_bounded_rate() {
    let conflicts = Conflicts::default();
    let _guard = tracing::subscriber::set_default(conflicts.clone());
    let source = NetworkNumberSource::Given(THIS_NETWORK);
    let options = ClientOptions::default().with_network_number(source);
    let site = open_site_from(true, ClientConfig::default(), options).await;
    let mut reports = site.client.network_reports();
    let second = Duration::from_secs(1);

    for agreeing in [number(THIS_NETWORK, 1), number(REMOTE_NETWORK, 0)] {
        broadcast_from(&site.inbound, &agreeing, &ROUTER).await;
        bounded(reports.recv()).await.unwrap();
        sleep(second).await;
        assert_eq!(conflicts.take(), []);
    }

    // One a second for five intervals and one second: logged as it starts
    // and as each interval ends.
    let interval = WARNING_INTERVAL.as_secs();
    for _ in 0..=5 * interval {
        broadcast_from(&site.inbound, &number(REMOTE_NETWORK, 1), &ROUTER).await;
        let heard = bounded(reports.recv()).await.unwrap().report;
        assert!(
            matches!(
                heard,
                NetworkReport::NetworkNumberIs { network, .. } if network == REMOTE_NETWORK
            ),
            "{heard:?}"
        );
        sleep(second).await;
    }
    let mut expected = vec![(Level::DEBUG, 1)];
    expected.extend([(Level::DEBUG, interval); 5]);
    assert_eq!(conflicts.take(), expected);

    // A burst inside one interval logs nothing more.
    for _ in 0..50 {
        broadcast_from(&site.inbound, &number(REMOTE_NETWORK, 1), &ROUTER).await;
    }
    sleep(second).await;
    assert_eq!(conflicts.take(), []);
    assert_eq!(site.client.network_number(), Some(THIS_NETWORK));
    assert!(site.settled().await.is_empty(), "{:?}", site.sent.frames());
    site.client.stop().await.unwrap();
}
