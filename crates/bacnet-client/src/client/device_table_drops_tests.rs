//! The count of the I-Ams the full discovery table dropped (#3253): each
//! message once, in either form an I-Am comes in and for an answer to a
//! lookup too, and nothing that isn't dropped for want of room. A scan
//! compares it from before with after, which tells of a table that was full
//! for a moment only.

use bacnet_transport::port::ReceivedNpdu;

use super::super::discovery_reserve_tests::{
    DEVICE, HOSTILE, N, Site, frame, i_am, i_am_taking, only, site, site_with,
};
use super::super::*;

/// A station the table holds no row for.
const NEW: [u8; 1] = [4];

impl Site {
    /// The client takes `frames` in; how far the count moved for them.
    async fn hears(&self, frames: impl IntoIterator<Item = ReceivedNpdu>) -> u64 {
        let before = self.client.device_table_drops();
        let mut events = self.client.device_events();
        for frame in frames {
            self.inbound.send(frame).await.unwrap();
        }
        // The first row's own I-Am, refreshing it, comes after them all.
        let first = 0u32.to_be_bytes();
        let marker = frame(&HOSTILE, Some((7, &first)), &i_am(100_000));
        self.inbound.send(marker).await.unwrap();
        loop {
            let event = bacnet_test_support::bounded(events.recv()).await.unwrap();
            if event.device.object_identifier.instance_number() == 100_000 {
                return self.client.device_table_drops() - before;
            }
        }
    }
}

/// Filling the table drops nothing. One I-Am from a new address then counts
/// once, and once more when it is repeated: messages, not devices.
#[tokio::test(start_paused = true)]
async fn each_i_am_the_full_table_drops_counts_once() {
    let site = site().await;
    assert!(site.client.device_table_full());
    assert_eq!(site.client.device_table_drops(), 0);
    let new = || frame(&NEW, None, &i_am(5_000));
    assert_eq!(site.hears([new()]).await, 1);
    assert_eq!(site.hears([new()]).await, 1);
    let routed = frame(&HOSTILE, Some((8, &NEW)), &i_am(5_000));
    assert_eq!(site.hears([routed, new(), new()]).await, 3);
    assert_eq!(site.client.device_table_drops(), 5);
}

/// The table is full for a moment while the answers to a scan come in, and
/// has room again when it ends: whether it is full says nothing then, and
/// the count, which clearing the table keeps, says that the scan missed
/// something.
#[tokio::test(start_paused = true)]
async fn a_scan_sees_that_the_table_was_full_for_a_moment() {
    let site = site().await;
    let client = &site.client;
    let before = client.device_table_drops();
    client.who_is(Broadcast::Local, None).await.unwrap();
    client.clear_devices().await;
    assert!(!client.device_table_full());
    assert_eq!(client.device_table_drops(), before + 1, "device N's answer");

    // The next scan, with room, misses nothing.
    let before = client.device_table_drops();
    client.who_is(Broadcast::Local, None).await.unwrap();
    assert!(client.get_device(N).await.unwrap().is_some());
    assert_eq!(client.device_table_drops(), before);
}

/// What gets a row doesn't count: an I-Am from an address the table holds,
/// for the same instance or another, and an answer to a lookup that takes
/// one of the rows kept for those.
#[tokio::test(start_paused = true)]
async fn an_i_am_that_has_or_takes_a_row_does_not_count() {
    let site = site().await;
    let held = 7u32.to_be_bytes();
    let again = frame(&HOSTILE, Some((7, &held)), &i_am(100_007));
    let another = frame(&HOSTILE, Some((7, &held)), &i_am(5_000));
    assert_eq!(site.hears([again, another]).await, 0);

    site.client.who_is(Broadcast::Local, only(N)).await.unwrap();
    assert!(site.client.get_device(N).await.unwrap().is_some());
    assert_eq!(site.client.discovered_devices().await.len(), 4_097);
    let refreshed = frame(&DEVICE, None, &i_am(N));
    assert_eq!(site.hears([refreshed]).await, 0);
    assert_eq!(site.client.device_table_drops(), 0);
}

/// An answer to a lookup past the four rows each has is dropped, and
/// counts.
#[tokio::test(start_paused = true)]
async fn a_dropped_answer_to_a_lookup_counts() {
    let site = site().await;
    let sought = N + 1;
    site.client
        .who_is(Broadcast::Local, only(sought))
        .await
        .unwrap();
    let answers = (10..14u8).map(|at| frame(&[at], None, &i_am(sought)));
    assert_eq!(site.hears(answers).await, 0, "four rows");
    let fifth = frame(&[14], None, &i_am(sought));
    assert_eq!(site.hears([fifth]).await, 1);
}

/// What is dropped for another reason than want of room doesn't count: a
/// Max APDU below 50 octets, which has its own count, and a known address
/// through another router. Nor does a registration by hand, which is no
/// I-Am and returns an error (#3248).
#[tokio::test(start_paused = true)]
async fn what_is_refused_for_another_reason_does_not_count() {
    let site = site().await;
    let client = &site.client;
    let small = frame(&NEW, None, &i_am_taking(5_000, 49));
    assert_eq!(site.hears([small]).await, 0);
    assert_eq!(client.below_minimum_max_apdu_i_ams(), 1);
    assert!(client.get_device(5_000).await.unwrap().is_none());

    // The client checks the path with a Who-Is, which device N answers too:
    // with a row of its own, that answer isn't dropped.
    client.who_is(Broadcast::Local, only(N)).await.unwrap();
    let held = 7u32.to_be_bytes();
    let elsewhere = frame(&NEW, Some((7, &held)), &i_am(100_007));
    assert_eq!(site.hears([elsewhere]).await, 0);

    client.add_device(5_000, &NEW).await.unwrap_err();
    let far = RoutedDeviceConfig {
        instance: 5_000,
        router_mac: HOSTILE.to_vec(),
        remote_network: 8,
        remote_mac: NEW.to_vec(),
        max_apdu_length: 1476,
        segmentation_supported: bacnet_types::enums::Segmentation::NO_SEGMENTATION,
        max_segments_accepted: None,
    };
    client.add_routed_device(far).await.unwrap_err();
    assert_eq!(client.device_table_drops(), 0);
}

/// An I-Am a router relays back from the client's own network lands on a
/// local row by the network's number (#1358), and counts as any other.
#[tokio::test(start_paused = true)]
async fn an_i_am_relayed_from_the_own_network_counts() {
    let known = NetworkNumberSource::Given(6);
    let site = site_with(ClientOptions::default().with_network_number(known)).await;
    let relayed = |instance| frame(&HOSTILE, Some((6, &NEW)), &i_am(instance));
    assert_eq!(site.hears([relayed(5_000)]).await, 1);
    // With a row of its own it doesn't.
    site.client
        .who_is(Broadcast::Local, only(5_000))
        .await
        .unwrap();
    assert_eq!(site.hears([relayed(5_000), relayed(5_000)]).await, 0);
    let row = site.client.get_device_at(0, &NEW).await.unwrap();
    assert_eq!(row.object_identifier.instance_number(), 5_000);
}
