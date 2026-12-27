//! A device that doesn't say which instance it is when a handle asks it by
//! the wildcard instance (#2833): refused, the question goes to it no more
//! for an hour; answered with an error that may pass, it goes with the next
//! handle or start that needs it. On paused time, on the tests' bus.

use std::sync::Arc;
use std::time::Duration;

use bacnet_client::client::{BACnetClient, ClientConfig};
use bacnet_encoding::apdu::Apdu;
use bacnet_transport::test_transport::{SendLog, TestTransport};
use bacnet_types::enums::ConfirmedServiceChoice;
use bacnet_types::request_settings::RequestSettings;

use super::test_bus::failure::{Failure, asks_name};
use super::test_bus::{Bus, N, TurnAway, at, name_of, requests, server, settle, stop};
use crate::client::Client;
use crate::device::Answer;
use crate::error::OpsError;
use crate::limits::RequestLimits;
use crate::watch::stream_tests::until;
use crate::watch::{State, Why};

const READ: ConfirmedServiceChoice = ConfirmedServiceChoice::READ_PROPERTY;

/// The APDU timeouts, in seconds, and the retries: a short pair without
/// retries, and the client's defaults.
const REQUESTS: [(u64, u8); 2] = [(3, 0), (6, 3)];

const HOUR: Duration = Duration::from_secs(3600);

/// A client at station 1 of `bus` that sends its requests so.
async fn client(bus: &Arc<Bus>, (timeout, retries): (u64, u8)) -> (Client<TestTransport>, SendLog) {
    let port = bus.port(1);
    let sent = port.sent();
    let config = ClientConfig {
        requests: RequestSettings::new()
            .with_apdu_timeout(Duration::from_secs(timeout))
            .with_apdu_retries(retries),
        ..ClientConfig::default()
    };
    let low = BACnetClient::start(config, port).await.unwrap();
    let limits = Arc::new(RequestLimits::new(0));
    (Client::new(Arc::new(low), limits), sent)
}

/// How often a device was asked which instance it is.
fn asked(log: &SendLog) -> usize {
    let frames = log.unicasts();
    let confirmed = frames.iter().filter_map(|frame| match frame.apdu() {
        Apdu::ConfirmedRequest(request) => Some(request.service_request),
        _ => None,
    });
    confirmed.filter(|request| asks_name(request)).count()
}

/// A device short of resources as a handle is made from its instance: it
/// answers neither the question nor the read of its own Device object, so
/// it isn't confirmed. The next handle asks it again, and is placed there.
#[tokio::test(start_paused = true)]
async fn a_device_that_aborted_the_question_is_confirmed_for_the_next_handle() {
    for settings in REQUESTS {
        let bus = Bus::new();
        let (client, sent) = client(&bus, settings).await;
        let servers = vec![server(bus.port(2), N, "A").await];
        bus.i_am(2, N);
        settle().await;
        bus.turn_away(2, 2, TurnAway::Abort);
        let Err(error) = client.device(N).await else {
            panic!("nothing confirms the device");
        };
        assert!(
            matches!(&error, OpsError::NotConfirmed { at: here, answer: Some(Answer::Unclear), .. }
                if *here == at(2)),
            "{error:?}"
        );
        assert_eq!((asked(&sent), requests(&sent, READ, 2)), (1, 2));
        assert!(!client.wildcard_refused(&at(2)));
        let device = client.device(N).await.unwrap();
        assert_eq!(device.address(), at(2));
        assert_eq!((asked(&sent), requests(&sent, READ, 2)), (2, 3), "by name");
        assert_eq!(client.said(&at(2)), Some(N));
        assert_eq!(name_of(&device).await.unwrap(), "A");
        stop(servers).await;
    }
}

/// The same device, watched through a handle made while it says it has
/// device N's object, but not its name: the point isn't confirmed at first,
/// and is subscribed once the device says its name, with no new watch.
#[tokio::test(start_paused = true)]
async fn a_watch_through_a_handle_goes_on_once_its_device_says_its_name() {
    for settings in REQUESTS {
        let bus = Bus::new();
        let (client, sent) = client(&bus, settings).await;
        let servers = vec![server(bus.port(2), N, "A").await];
        bus.i_am(2, N);
        settle().await;
        bus.unnamed(2, Some(Failure::BUSY));
        let device = client.device(N).await.unwrap();
        let mut watch = client.watch([device.point("ai:1").unwrap()]).unwrap();
        let update = until(&mut watch, |u| u.state != State::Starting).await;
        let why = Why::Unconfirmed;
        assert_eq!(update.state, State::Unreachable { why });
        assert!(update.value.is_none());
        bus.unnamed(2, None);
        let update = until(&mut watch, |u| u.state == State::Subscribed).await;
        assert_eq!(update.at, at(2));
        assert!(update.value.is_some(), "{update:?}");
        assert_eq!(asked(&sent), 3, "the handle, the start, and once alone");
        drop((watch, device));
        settle().await;
        stop(servers).await;
    }
}

/// A device with no object by the wildcard instance, said to be N, which it
/// isn't: each handle for N asks it, by the wildcard instance once an hour
/// and by N's own Device object each time.
#[tokio::test(start_paused = true)]
async fn a_refused_question_goes_once_an_hour_for_handles() {
    for settings in REQUESTS {
        let bus = Bus::new();
        let (client, sent) = client(&bus, settings).await;
        let servers = vec![server(bus.port(2), N + 5, "other").await];
        bus.unnamed(2, Some(Failure::UNKNOWN_OBJECT));
        // One a ten minutes, so the table keeps the device's row.
        let every = HOUR / 6;
        for handle in 0..=7 {
            bus.i_am(2, N);
            settle().await;
            let Err(error) = client.device(N).await else {
                panic!("the device is another");
            };
            assert!(
                matches!(
                    error,
                    OpsError::NotConfirmed {
                        answer: Some(Answer::Not),
                        ..
                    }
                ),
                "{error:?}"
            );
            let questions = if handle < 6 { 1 } else { 2 };
            assert_eq!(asked(&sent), questions, "{settings:?}, handle {handle}");
            assert_eq!(requests(&sent, READ, 2), questions + handle + 1);
            tokio::time::sleep(every).await;
        }
        stop(servers).await;
    }
}
