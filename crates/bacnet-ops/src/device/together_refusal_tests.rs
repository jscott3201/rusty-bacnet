//! Questions of which device answers where, asked inside
//! [`Device::together`] (#3231) and held back there: the caller hears that,
//! never that the device is unknown, unconfirmed or claimed twice.

use bacnet_server::server::BACnetServer;
use bacnet_transport::test_transport::{SendLog, TestTransport};
use bacnet_types::enums::ConfirmedServiceChoice;
use bacnet_types::error::Error;

use super::confirm::Answer;
use super::test_bus::{
    Bus, N, at, client, name_of, past_provisional, requests, server, settle, stop, who_is,
};
use super::*;
use crate::client::RESOLVE_WAIT;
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

/// A following handle whose address the table has another device at asks
/// that device before a read or a write. Held back by requests others keep
/// together there, the question ends the call: nothing is read or written
/// unasked, though those may be done before the next request. Asked once
/// they are, the device says that it is another one.
#[tokio::test(start_paused = true)]
async fn a_request_whose_question_was_held_back_never_goes() {
    const WRITE: ConfirmedServiceChoice = ConfirmedServiceChoice::WRITE_PROPERTY;
    let bus = Bus::new();
    let (client, sent) = client(&bus).await;
    let mut first = server(bus.port(2), N, "A").await;
    bus.i_am(2, N);
    settle().await;
    let device = client.device(N).await.unwrap();
    first.stop().await.unwrap();
    let servers = vec![
        server(bus.port(2), N + 1, "other").await,
        server(bus.port(3), N + 2, "own").await,
    ];
    bus.i_am(2, N + 1);
    settle().await;
    let (there, own) = (
        client.device(at(2)).await.unwrap(),
        client.device(at(3)).await.unwrap(),
    );
    let holding = there.together(longest(60_000), async {
        name_of(&there).await.unwrap();
        tokio::time::sleep(Duration::from_secs(20)).await;
    });
    let asking = own.together(longest(60_000), async {
        name_of(&own).await.unwrap();
        settle().await;
        let asked = requests(&sent, READ, 2);
        // Where the next read and write would go: nowhere, not `at(2)`.
        let why = TogetherError::GateHeld;
        let to = device.target().await;
        assert!(
            matches!(&to, Err(Error::Together(held)) if *held == why),
            "{to:?}"
        );
        let to = device.write_target().await.unwrap_err();
        assert!(held(&to, why), "{to:?}");
        let error = name_of(&device).await.unwrap_err();
        assert!(held(&error, why), "{error:?}");
        let error = device.write("ai:1 oos", "true", None).await.unwrap_err();
        assert!(held(&error, why), "{error:?}");
        assert_eq!(requests(&sent, READ, 2), asked);
    });
    tokio::join!(holding, asking);
    let error = device.write("ai:1 oos", "true", None).await.unwrap_err();
    let other = Some(Answer::Is(N + 1));
    assert!(
        matches!(&error, OpsError::NotConfirmed { answer, .. } if *answer == other),
        "{error:?}"
    );
    assert_eq!(requests(&sent, WRITE, 2), 0);
    stop(servers).await;
}

type Lab = (
    Client<TestTransport>,
    SendLog,
    Device<TestTransport>,
    Vec<BACnetServer<TestTransport>>,
);

/// A following handle at station 2, whose device has gone from there to
/// station 3, which alone answered the Who-Is of the handle's first
/// timeout: its next one moves it, once station 2 was asked which device it
/// is, in vain, and station 3 answered that as the device.
async fn gone() -> Lab {
    let bus = Bus::new();
    let (client, sent) = client(&bus).await;
    let mut servers = vec![server(bus.port(2), N, "A").await];
    let device = client.device(N).await.unwrap();
    past_provisional().await;
    bus.silence(2);
    servers.push(server(bus.port(3), N, "B").await);
    servers.push(server(bus.port(4), N + 1, "own").await);
    assert!(name_of(&device).await.unwrap_err().timed_out());
    tokio::time::sleep(RESOLVE_WAIT).await;
    (client, sent, device, servers)
}

/// The handle of [`gone`], kept together for `millis`, reads in vain and
/// asks station 2 `questions` times before its time is over, so the next
/// question is held back. The read ends with its own timeout, and the
/// handle stays. Its next read, alone, moves it.
async fn a_timeout_whose_question_is_held_back(millis: u64, questions: usize) {
    let (_client, sent, device, servers) = gone().await;
    let asked = requests(&sent, READ, 2);
    let read = device.together(longest(millis), name_of(&device)).await;
    let error = read.unwrap_err();
    assert!(error.timed_out(), "{error:?}");
    assert_eq!(requests(&sent, READ, 2), asked + 1 + questions);
    assert_eq!(requests(&sent, READ, 3), 0);
    assert_eq!(device.address(), at(2));
    assert_eq!(name_of(&device).await.unwrap(), "B");
    assert_eq!(device.address(), at(3));
    stop(servers).await;
}

/// Held back is the question whether the device is still at its address.
#[tokio::test(start_paused = true)]
async fn a_timeout_stays_one_when_the_old_address_cant_be_asked() {
    a_timeout_whose_question_is_held_back(500, 0).await;
}

/// The same when requests kept together by others hold the old address, so
/// that the new one could be asked: it isn't, as the old one wasn't.
#[tokio::test(start_paused = true)]
async fn a_timeout_moves_no_handle_while_others_hold_the_old_address() {
    let (client, sent, device, servers) = gone().await;
    let own = client.device(at(4)).await.unwrap();
    let old = client.device(at(2)).await.unwrap();
    let reading = own.together(longest(60_000), name_of(&device));
    // They come while that read is out, and get the gate as it ends.
    let holding = old.together(longest(60_000), async {
        settle().await;
        let error = name_of(&old).await.unwrap_err();
        assert!(error.timed_out(), "{error:?}");
    });
    let (read, ()) = tokio::join!(reading, holding);
    let error = read.unwrap_err();
    assert!(error.timed_out(), "{error:?}");
    assert_eq!(requests(&sent, READ, 3), 0);
    assert_eq!(device.address(), at(2));
    stop(servers).await;
}

/// The old address was asked, and is silent; held back is the question
/// whether the device is at the new one.
#[tokio::test(start_paused = true)]
async fn a_timeout_stays_one_when_the_new_address_cant_be_asked() {
    a_timeout_whose_question_is_held_back(1_500, 1).await;
}

/// The look for a device, held back, finds none missing: neither the
/// Who-Is of a new handle by instance, nor the question of a handle at an
/// address nobody asked before.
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
        let nowhere = client.device(at(9)).await.unwrap();
        let error = nowhere.resolve_instance().await.unwrap_err();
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
