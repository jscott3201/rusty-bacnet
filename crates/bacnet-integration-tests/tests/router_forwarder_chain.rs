//! Two routers in a row (#3379): 10 to 20 and 20 to 30, each with a
//! Notification Forwarder that names both its networks by number. Before
//! the loop rules of Clause 12.51 held on a router, one notification went
//! back and forth between them without end.

use std::time::Duration;

use bacnet_network::router::{BACnetRouter, RouterOptions, RouterPort};
use bacnet_server::server::BACnetServer;
use bacnet_transport::loopback::LoopbackTransport;
use bacnet_transport::test_transport::{SendLog, SendMode, TestTransport};
use tokio::time::sleep;

use crate::router_application_node_paths::DEVICE;
use crate::router_forwarder::*;

/// The event notifications in `log`, since the last look.
fn heard(log: &SendLog) -> usize {
    let frames = log.take();
    (frames.iter())
        .filter(|frame| !frame.decode_npdu().is_network_message())
        .filter(|frame| copy_of(&frame.apdu()).is_some())
        .count()
}

/// Scheduler rounds enough for one notification's copies to get everywhere
/// they go.
const ROUNDS: usize = 1000;

/// A notification on network 10 makes one copy on 20 and one on 30, none
/// back on 10 from the first router or on 20 from the second, and nothing
/// more as time goes on. The same the other way round.
#[tokio::test(start_paused = true)]
async fn one_notification_crosses_two_forwarding_routers_once() {
    // Network 20 joins the routers: a pair of link ends that logs what each
    // sends. Networks 10 and 30 are doubles the test drives.
    let (first, second) = LoopbackTransport::pair(vec![1], vec![2]);
    let shared = |end: LoopbackTransport| {
        TestTransport::builder()
            .inner(end)
            .unicast(SendMode::Forward)
            .broadcast(SendMode::Forward)
            .build()
    };
    let (first, second) = (shared(first), shared(second));
    let edge = || {
        let (inbound, rx) = tokio::sync::mpsc::channel(4);
        let transport = TestTransport::builder().local_mac(&[ROUTER]).inbound(rx);
        (transport.build(), inbound)
    };
    let ((ten, on_10), (thirty, on_30)) = (edge(), edge());
    // In the order the notification meets them, from 10.
    let logs = [ten.sent(), first.sent(), second.sent(), thirty.sent()];

    let mut routers = Vec::new();
    let mut hosts = Vec::new();
    for (instance, ports) in [
        (DEVICE, [(ten, 10), (first, 20)]),
        (DEVICE + 1, [(second, 20), (thirty, 30)]),
    ] {
        let networks = ports.each_ref().map(|(_, network)| everyone_on(*network));
        let ports = ports.map(|(link, network)| RouterPort::new(link, network));
        let started = BACnetRouter::start(ports.into(), RouterOptions::new())
            .await
            .unwrap();
        let (router, port, _) = started.into_application_port();
        let (identity, mut database) = crate::router_application_node::hosted(instance, 1476);
        database.add(Box::new(forwarder(&networks))).unwrap();
        let server = BACnetServer::generic_builder().device(identity);
        let server = server.database(database).transport(port).build().await;
        routers.push(router);
        hosts.push(server.unwrap());
    }
    sleep(Duration::from_secs(60)).await;
    assert_eq!(logs.each_ref().map(heard), [0; 4]);

    for (inbound, copies) in [(on_10, [0, 1, 0, 1]), (on_30, [1, 0, 1, 0])] {
        put(&inbound, &notification(), SENDER, true, None).await;
        // Counted before any sleep: copies that go round without end never
        // leave the runtime idle, so the paused clock would stand still and
        // a sleep here would hang instead of failing.
        for _ in 0..ROUNDS {
            tokio::task::yield_now().await;
        }
        assert_eq!(logs.each_ref().map(heard), copies);
        // An hour later there is still nothing more.
        sleep(Duration::from_secs(3600)).await;
        assert_eq!(logs.each_ref().map(heard), [0; 4]);
    }
    for host in &mut hosts {
        host.stop().await.unwrap();
    }
    for router in &mut routers {
        router.stop().await.unwrap();
    }
}
