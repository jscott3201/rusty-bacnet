//! [`Device::together`] (#3231) on the bus: what its refusal says and
//! leaves alone, other devices' polls beside a silent one, a handle that
//! moves, and a resolution that waits for the unit.

use std::sync::atomic::{AtomicBool, Ordering};

use bacnet_types::enums::ConfirmedServiceChoice;
use tokio::time::Instant;

use super::test_bus::{
    Bus, N, at, client, mac, name_of, past_provisional, requests, server, settle, stop,
};
use super::*;
use crate::inventory::InventoryOptions;
use crate::limits::{TogetherError, TogetherOptions};

const WRITE: ConfirmedServiceChoice = ConfirmedServiceChoice::WRITE_PROPERTY;
const READ: ConfirmedServiceChoice = ConfirmedServiceChoice::READ_PROPERTY;

fn longest(millis: u64) -> TogetherOptions {
    TogetherOptions::new().with_longest(Duration::from_millis(millis))
}

/// A request refused once the longest time is over, or for a device that
/// another unit holds, says that nothing was sent: a local failure, no
/// silence of the device's and no answer. For a write as for a read,
/// through a handle that follows its instance: nothing goes out, no
/// Who-Is either, and the handle stays where it is.
#[tokio::test(start_paused = true)]
async fn a_refusal_says_nothing_was_sent_and_moves_no_handle() {
    let bus = Bus::new();
    let (client, sent) = client(&bus).await;
    let servers = vec![
        server(bus.port(2), N, "A").await,
        server(bus.port(3), N + 1, "B").await,
    ];
    let device = client.device(N).await.unwrap();
    let other = client.device(N + 1).await.unwrap();
    past_provisional().await;
    // Another address claims the instance, where a read that timed out
    // would look for it.
    bus.i_am(4, N);
    settle().await;
    let before = std::cell::Cell::new(0);
    let refused = |error: OpsError, why: TogetherError| {
        assert!(
            matches!(error, OpsError::Together(held) if held == why),
            "{error:?}"
        );
        assert!(error.failed_locally(), "{error}");
        assert!(!error.unreachable() && !error.timed_out());
        assert!(error.remote().is_none() && error.written().is_none());
        assert!(error.to_string().starts_with("not sent: "), "{error}");
    };
    let holding = other.together(longest(60_000), async {
        name_of(&other).await.unwrap();
        tokio::time::sleep(Duration::from_secs(2)).await;
    });
    let asking = device.together(longest(1_000), async {
        name_of(&device).await.unwrap();
        settle().await;
        before.set(sent.unicasts().len() + sent.broadcasts().len());
        let write = other.write("ai:1 oos", "true", None).await;
        refused(write.unwrap_err(), TogetherError::GateHeld);
        refused(name_of(&other).await.unwrap_err(), TogetherError::GateHeld);
        tokio::time::sleep(Duration::from_secs(1)).await;
        let over = TogetherError::TimeOver;
        let write = device.write("ai:1 oos", "true", None).await;
        refused(write.unwrap_err(), over);
        refused(name_of(&device).await.unwrap_err(), over);
        refused(
            device
                .read_many(["ai:1 pv", "ai:1 units"])
                .await
                .unwrap_err(),
            over,
        );
        refused(device.list_objects().await.unwrap_err(), over);
        refused(device.describe_device().await.unwrap_err(), over);
        refused(device.alarms(None).await.unwrap_err(), over);
        let inventory = device.inventory(&InventoryOptions::new()).await;
        refused(inventory.unwrap_err(), over);
        let discovered = client.discover(crate::Discover::default()).await;
        refused(discovered.unwrap_err(), over);
    });
    tokio::join!(holding, asking);
    assert_eq!(
        sent.unicasts().len() + sent.broadcasts().len(),
        before.get(),
        "nothing was sent"
    );
    assert_eq!((device.address(), other.address()), (at(2), at(3)));
    // Sent again after the unit, the write goes where it would have.
    device.write("ai:1 oos", "true", None).await.unwrap();
    assert_eq!(requests(&sent, WRITE, 2), 1);
    assert_eq!(requests(&sent, WRITE, 3) + requests(&sent, READ, 4), 0);
    stop(servers).await;
}

/// A unit on a device that doesn't answer: another device is polled on
/// the second all the while. The unit's own requests each take the
/// client's whole budget, a second here, so the default time lets four go.
#[tokio::test(start_paused = true)]
async fn a_silent_device_holds_no_other_device_up() {
    let bus = Bus::new();
    let (client, sent) = client(&bus).await;
    let servers = vec![server(bus.port(2), N, "A").await];
    let silent = client.device(at(3)).await.unwrap();
    let polled = client.device(at(2)).await.unwrap();
    let start = Instant::now();
    let done = AtomicBool::new(false);
    let unit = async {
        let error = silent
            .together(TogetherOptions::default(), async {
                loop {
                    let error = name_of(&silent).await.unwrap_err();
                    if !error.timed_out() {
                        return error;
                    }
                }
            })
            .await;
        assert!(matches!(error, OpsError::Together(TogetherError::TimeOver)));
        assert_eq!(Instant::now() - start, Duration::from_secs(4));
        done.store(true, Ordering::Relaxed);
    };
    let polls = async {
        let mut tick = tokio::time::interval(Duration::from_millis(500));
        while !done.load(Ordering::Relaxed) {
            let due = tick.tick().await;
            assert_eq!(name_of(&polled).await.unwrap(), "A");
            assert_eq!(Instant::now(), due, "answered as it was due");
        }
    };
    tokio::join!(unit, polls);
    assert_eq!(requests(&sent, READ, 3), 4);
    assert!(requests(&sent, READ, 2) >= 8);
    stop(servers).await;
}

/// A handle that finds its device elsewhere inside a unit holds it there:
/// the read that moves it, the write after and the read back, with no
/// other request to the new address between them.
#[tokio::test(start_paused = true)]
async fn a_unit_moves_with_its_handle() {
    let bus = Bus::new();
    let (client, sent) = client(&bus).await;
    let mut servers = vec![server(bus.port(2), N, "A").await];
    let device = client.device(N).await.unwrap();
    past_provisional().await;
    servers.push(server(bus.port(3), N, "moved").await);
    client.low_level().clear_devices().await;
    bus.i_am(3, N);
    settle().await;
    bus.silence(2);
    let there = client.device(at(3)).await.unwrap();
    let read = AtomicBool::new(false);
    let unit = device.together(longest(60_000), async {
        assert_eq!(name_of(&device).await.unwrap(), "moved");
        read.store(true, Ordering::Relaxed);
        tokio::time::sleep(Duration::from_secs(1)).await;
        device.write("ai:1 oos", "true", None).await.unwrap();
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert_eq!(device.read("ai:1 oos").await.unwrap().text, "true");
        requests(&sent, READ, 3)
    });
    let poll = async {
        while !read.load(Ordering::Relaxed) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let polled = there.read("ai:1 units").await;
        polled.unwrap();
        (requests(&sent, WRITE, 3), requests(&sent, READ, 3))
    };
    let (reads, polled) = tokio::join!(unit, poll);
    assert_eq!(polled, (1, reads + 1), "the poll went after the unit");
    assert_eq!(device.address(), at(3));
    let last = sent.unicasts().pop().unwrap();
    assert_eq!(last.mac.as_slice(), mac(3));
    stop(servers).await;
}

/// Another task's resolution of an instance waits for the device a unit
/// holds, to ask it which it is. The unit resolves the same instance
/// itself meanwhile, not waiting for that one, and both end.
#[tokio::test(start_paused = true)]
async fn a_unit_doesnt_wait_for_a_resolution_that_waits_for_it() {
    let bus = Bus::new();
    let (client, _sent) = client(&bus).await;
    let servers = vec![server(bus.port(2), N, "A").await];
    let pinned = client.device(at(2)).await.unwrap();
    let start = Instant::now();
    let unit = pinned.together(longest(60_000), async {
        name_of(&pinned).await.unwrap();
        // The other resolution has sent its Who-Is and waits by now.
        tokio::time::sleep(Duration::from_secs(1)).await;
        let device = client.device(N).await.unwrap();
        assert_eq!(name_of(&device).await.unwrap(), "A");
    });
    let resolving = async {
        settle().await;
        client.device(N).await.unwrap()
    };
    let ((), device) = tokio::join!(unit, resolving);
    assert_eq!(device.address(), at(2));
    assert!(Instant::now() - start < Duration::from_secs(5));
    stop(servers).await;
}
