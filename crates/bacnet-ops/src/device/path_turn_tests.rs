//! The requests of [`Device`] handles to the devices behind one router
//! (#3188): one at a time on the path there, so those that wait behind a
//! silent device leave by the rate and not all at once, and a log page's
//! requests let others go between them.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use bacnet_client::log_reader::LogCursor;
use bacnet_network::router::{BACnetRouter, RouterOptions, RouterPort, StartedRouter};
use bacnet_types::enums::ObjectType;
use bacnet_types::primitives::ObjectIdentifier;
use bacnet_types::request_settings::RequestSettings;
use bacnet_types::sync::MutexExt;
use tokio::task::JoinSet;
use tokio::time::Instant;

use super::one_station_tests::{answer, site_with};
use super::test_bus::{Bus, client_on, mac, name_of, server, server_of, stop};
use super::*;
use crate::client::Discover;
use crate::client::tests::trend;
use crate::limits::RequestLimits;

fn ms(millis: u64) -> Duration {
    Duration::from_millis(millis)
}

/// Twenty reads of other devices behind a silent one, with the client's
/// default timeout and retries and at most ten requests a second: they wait
/// for its whole budget, and then leave 100 ms apart in the order they
/// came. A discovery on that network waits for none of them.
#[tokio::test(start_paused = true)]
async fn reads_behind_a_silent_device_leave_by_the_rate() {
    const SILENT: u8 = 1;
    let macs: Vec<[u8; 1]> = (1..=21).map(|mac| [mac]).collect();
    let stations: Vec<(u16, &[u8])> = macs.iter().map(|mac| (5, &mac[..])).collect();
    let went = Arc::new(Mutex::new(Vec::new()));
    let log = Arc::clone(&went);
    let from = Instant::now();
    let (client, _sent) = site_with(
        &stations,
        RequestSettings::default(),
        RequestLimits::new(10),
        move |frame| {
            let to = frame.decode_npdu().destination.unwrap();
            let to = to.mac_address.first().copied();
            log.locked().push((to, from.elapsed()));
            match to {
                None | Some(SILENT) => Vec::new(),
                Some(_) => answer(frame),
            }
        },
    )
    .await;
    assert!(from.elapsed().is_zero(), "{:?}", from.elapsed());
    let mut reads = JoinSet::new();
    for mac in 1..=21 {
        let client = client.clone();
        reads.spawn(async move {
            tokio::time::sleep(ms(5 * u64::from(mac - SILENT))).await;
            let device = client.device(DeviceAddress::new(5, &[mac]).unwrap());
            (mac, device.await.unwrap().read("ai:1 pv").await)
        });
    }
    let discovery = async {
        tokio::time::sleep(ms(5_000)).await;
        let request = Discover::network(5).wait(ms(500));
        client.discover(request).await.unwrap();
    };
    let (read, ()) = tokio::join!(reads.join_all(), discovery);
    for (mac, read) in read {
        let refused = matches!(read, Err(OpsError::Refused { .. }));
        assert_eq!(refused, mac != SILENT, "{mac}: {read:?}");
    }
    let went = went.locked().clone();
    let attempts = |n: u64| (Some(SILENT), ms(n));
    let mut expected = vec![attempts(0), (None, ms(5_000))];
    expected.extend([6_000, 12_000, 18_000].map(attempts));
    expected.extend((0..20).map(|n: u8| (Some(n + 2), ms(24_000 + 100 * u64::from(n)))));
    assert_eq!(went, expected);
}

/// The first page of a log takes four requests: three for its counts, and
/// the range. A read of another device behind the router that comes
/// meanwhile goes after the first, while one of the log's own device waits
/// for the page.
#[tokio::test(start_paused = true)]
async fn a_log_page_lets_another_device_go_between_its_requests() {
    let (near, two) = (Bus::new(), Bus::new());
    let ports = vec![
        RouterPort::new(near.port(254), 1),
        RouterPort::new(two.port(254), 2),
    ];
    let StartedRouter { mut router, .. } = BACnetRouter::start(ports, RouterOptions::new())
        .await
        .unwrap();
    let servers = vec![
        server_of(two.port(5), 1005, Box::new(trend(3))).await,
        server(two.port(6), 1006, "other").await,
    ];
    let (client, sent) = client_on(near.port(1)).await;
    let found = client.discover(Discover::network(2).wait(ms(500))).await;
    assert_eq!(found.unwrap().len(), 2);
    let at = |station| client.device(DeviceAddress::new(2, &mac(station)).unwrap());
    let (device, other) = (at(5).await.unwrap(), at(6).await.unwrap());
    sent.clear();
    let log = ObjectIdentifier::new(ObjectType::TREND_LOG, 1).unwrap();
    let (page, own, name) = tokio::join!(
        device.read_trend(log, LogCursor::Oldest, 2),
        device.read("trend-log:1 object-name"),
        name_of(&other),
    );
    page.unwrap();
    own.unwrap();
    assert_eq!(name.unwrap(), "other");
    let stations: Vec<u8> = sent
        .unicasts()
        .iter()
        .map(|frame| frame.decode_npdu().destination.unwrap().mac_address[3])
        .collect();
    assert_eq!(stations, [5, 6, 5, 5, 5, 5]);
    stop(servers).await;
    router.stop().await.unwrap();
}
