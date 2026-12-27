//! Questions of which device answers where, asked inside
//! [`Device::together`] (#3231) and held back there: the caller hears that,
//! never that the device is unknown, unconfirmed or claimed twice.

use bacnet_types::enums::ConfirmedServiceChoice;

use super::confirm::Answer;
use super::test_bus::{Bus, N, at, client, name_of, requests, server, settle, stop, who_is};
use super::*;
use crate::limits::{Overlay, TogetherError, TogetherOptions};

const READ: ConfirmedServiceChoice = ConfirmedServiceChoice::READ_PROPERTY;

fn longest(millis: u64) -> TogetherOptions {
    TogetherOptions::new().with_longest(Duration::from_millis(millis))
}

fn held(error: &OpsError, why: TogetherError) -> bool {
    matches!(error, OpsError::Together(held) if *held == why)
}

/// A following handle whose address another device took asks that device,
/// then the one at the other address that claims its instance; the longest
/// time is over between the two. The device isn't unknown, and the handle
/// moves with its next read.
#[tokio::test(start_paused = true)]
async fn a_move_cut_off_by_the_longest_time_leaves_no_unknown_device() {
    let bus = Bus::new();
    let (client, sent) = client(&bus).await;
    let mut first = server(bus.port(2), N, "A").await;
    bus.i_am(2, N);
    settle().await;
    let device = client.device(N).await.unwrap();
    first.stop().await.unwrap();
    let servers = vec![
        server(bus.port(2), N + 1, "other").await,
        server(bus.port(3), N, "B").await,
    ];
    bus.i_am(2, N + 1);
    bus.i_am(3, N);
    tokio::time::sleep(Duration::from_secs(2)).await;
    client.limits().set_overlay(Some(&Overlay {
        global: 1,
        network: 0,
        rates: Vec::new(),
    }));
    let asked = requests(&sent, READ, 2);
    let error = device.together(longest(500), name_of(&device)).await;
    let error = error.unwrap_err();
    assert!(held(&error, TogetherError::TimeOver), "{error:?}");
    assert_eq!(requests(&sent, READ, 2), asked + 1, "the one there first");
    assert_eq!(requests(&sent, READ, 3), 0);
    assert_eq!(device.address(), at(2));
    assert_eq!(name_of(&device).await.unwrap(), "B");
    assert_eq!(device.address(), at(3));
    stop(servers).await;
}

/// A new handle's placement, and a front end's own, whose claims are asked
/// while others hold one of them: with one claim the instance isn't
/// unconfirmed, with two it isn't ambiguous. Once those are done it is
/// placed.
#[tokio::test(start_paused = true)]
async fn a_placement_held_back_leaves_no_doubt_about_the_device() {
    for claims in [1, 2] {
        let bus = Bus::new();
        let (client, _sent) = client(&bus).await;
        let servers = vec![
            server(bus.port(2), N, "A").await,
            server(bus.port(3), N + 1, "B").await,
        ];
        let device = client.device(at(2)).await.unwrap();
        let other = client.device(at(3)).await.unwrap();
        bus.i_am(3, N + 1);
        if claims == 2 {
            // Nobody answers there.
            bus.i_am(4, N + 1);
        }
        settle().await;
        let holding = other.together(longest(60_000), async {
            name_of(&other).await.unwrap();
            tokio::time::sleep(Duration::from_secs(20)).await;
        });
        let asking = device.together(longest(60_000), async {
            name_of(&device).await.unwrap();
            settle().await;
            let error = client.device(N + 1).await.err().unwrap();
            assert!(held(&error, TogetherError::GateHeld), "{error:?}");
            let low = client.low_level();
            let placed = place_instance(low, client.limits(), N + 1, None, None, &|_| None);
            let placed = placed.await.unwrap();
            let error = placed.placed.as_ref().unwrap_err();
            assert!(held(error, TogetherError::GateHeld), "{error:?}");
            let asked = Answer::Together(TogetherError::GateHeld);
            assert!(placed.asked.contains(&(at(3), asked)), "{placed:?}");
            let refusal = placed.refusal("B", &DeviceAddress::to_string);
            assert_eq!(refusal, Some(error.to_string()));
        });
        tokio::join!(holding, asking);
        let placed = client.device(N + 1).await.unwrap();
        assert_eq!(placed.address(), at(3));
        stop(servers).await;
    }
}

/// A Who-Is held back isn't one nobody answered: a front end's placement
/// that would have looked for the instance says so.
#[tokio::test(start_paused = true)]
async fn a_look_held_back_finds_no_device_missing() {
    let bus = Bus::new();
    let (client, sent) = client(&bus).await;
    let servers = vec![server(bus.port(2), N, "A").await];
    let device = client.device(at(2)).await.unwrap();
    let unit = device.together(longest(500), async {
        name_of(&device).await.unwrap();
        tokio::time::sleep(Duration::from_secs(1)).await;
        let before = who_is(&sent);
        let error = client.device(N + 1).await.err().unwrap();
        assert!(held(&error, TogetherError::TimeOver), "{error:?}");
        let error = client.device(at(9)).await.unwrap();
        let error = name_of(&error).await.unwrap_err();
        assert!(held(&error, TogetherError::TimeOver), "{error:?}");
        assert_eq!(who_is(&sent), before);
    });
    unit.await;
    stop(servers).await;
}

/// A read that timed out keeps its own error when the Who-Is that would
/// look for the device is held back; that one counts as not asked, so the
/// next timeout sends it.
#[tokio::test(start_paused = true)]
async fn a_look_held_back_after_a_timeout_goes_with_the_next() {
    let bus = Bus::new();
    let (client, sent) = client(&bus).await;
    let servers = vec![server(bus.port(2), N, "A").await];
    let device = client.device(N).await.unwrap();
    bus.silence(2);
    let before = who_is(&sent);
    let error = device.together(longest(500), name_of(&device)).await;
    assert!(error.unwrap_err().timed_out());
    assert_eq!(who_is(&sent), before);
    assert!(name_of(&device).await.unwrap_err().timed_out());
    assert_eq!(who_is(&sent), before + 1);
    stop(servers).await;
}
