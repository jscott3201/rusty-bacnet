//! A write to a device behind a router waits for the path there too, which
//! a request to another station of its network may hold for as long as a
//! silent device's answer is waited for (#3188). What is announced in that
//! wait is judged as in one for the device's own turn (#3268).

use std::sync::Arc;
use std::time::Duration;

use bacnet_client::client::{BACnetClient, ClientConfig};
use bacnet_transport::test_transport::TestTransport;
use bacnet_types::enums::{ConfirmedServiceChoice, ObjectType};
use bacnet_types::primitives::ObjectIdentifier;
use bacnet_types::request_settings::RequestSettings;
use tokio::time::{Instant, sleep};

use super::contest_tests::{SETTINGS, write};
use super::routed_tests::Routed;
use super::test_bus::{N, mac, requests, server, settle, stop, who_is};
use super::*;
use crate::limits::RequestLimits;
use crate::watch::{Binding, Point, Watched};

const WRITE: ConfirmedServiceChoice = ConfirmedServiceChoice::WRITE_PROPERTY;
const SECOND: Duration = Duration::from_secs(1);

fn on_three(n: u8) -> DeviceAddress {
    DeviceAddress::new(3, &mac(n)).unwrap()
}

/// What the write waits for.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Held {
    /// The turn of its own device.
    Device,
    /// The path, which another request under the same limits holds, to a
    /// station that answers nothing.
    Path,
}

/// The devices at stations 6 and 7 of network 3, the second one silent, and
/// a handle placed on station 6's lone claim to N.
async fn placed() -> (Routed, Device<TestTransport>) {
    placed_in(Routed::new(|near| near.port(1)).await).await
}

async fn placed_in(mut lab: Routed) -> (Routed, Device<TestTransport>) {
    lab.servers
        .push(server(lab.three.port(7), N, "seven").await);
    lab.three.silence(7);
    // Station 9, which answers nothing.
    lab.near.i_am_from(254, Some((3, &mac(9))), 900);
    settle().await;
    let device = lab.client.device("3:1001").await.unwrap();
    assert_eq!(device.address(), on_three(6));
    (lab, device)
}

/// Write to `device` once `held` is taken, `meanwhile` a third of a second
/// later, and let it go with the path free after it.
async fn waited(
    (lab, device): (&Routed, &Device<TestTransport>),
    held: Held,
    meanwhile: impl FnOnce(),
) -> Result<(), OpsError> {
    let silent = lab.client.device(on_three(9)).await.unwrap();
    let holds = async {
        match held {
            Held::Device => {
                let busy = lab.client.limits().turn(&on_three(6)).await.unwrap();
                sleep(SECOND).await;
                drop(busy);
            }
            Held::Path => assert!(silent.read("ai:1 pv").await.unwrap_err().timed_out()),
        }
    };
    let ((), wrote, ()) = tokio::join!(
        holds,
        async {
            tokio::task::yield_now().await;
            write(device).await
        },
        async {
            sleep(SECOND / 3).await;
            meanwhile();
            settle().await;
            assert_eq!(requests(&lab.sent, WRITE, 254), 0, "{held:?}: it waits");
        }
    );
    let limits = lab.client.limits();
    let free = tokio::time::timeout(SECOND, limits.turn(&on_three(6))).await;
    drop(free.expect("the turn is free").unwrap());
    wrote
}

/// Another station of the network claims N meanwhile. One that answers as N
/// leaves it ambiguous, with nothing sent; one that doesn't costs the
/// question, and the write goes, once.
#[tokio::test(start_paused = true)]
async fn a_claim_while_a_write_waits_for_the_path_is_asked_first() {
    for held in [Held::Device, Held::Path] {
        for answers in [true, false] {
            let what = format!("{held:?}, answers {answers}");
            let (lab, device) = placed().await;
            let looked = who_is(&lab.sent);
            let wrote = waited((&lab, &device), held, || {
                let claimant = if answers { 7 } else { 8 };
                if answers {
                    lab.three.unsilence(7);
                }
                lab.near.i_am_from(254, Some((3, &mac(claimant))), N);
            })
            .await;
            if answers {
                let claims = [on_three(6), on_three(7)];
                assert!(
                    matches!(&wrote, Err(OpsError::Ambiguous { instance: N, candidates })
                        if *candidates == claims),
                    "{what}: {wrote:?}"
                );
            } else {
                wrote.unwrap();
            }
            let writes = requests(&lab.sent, WRITE, 254);
            assert_eq!(writes, usize::from(!answers), "{what}");
            assert_eq!(who_is(&lab.sent), looked + 1, "{what}");
            lab.stop().await;
        }
    }
}

/// The station itself announces another instance meanwhile, as another
/// device has its address now: it is asked, and gets nothing. One that
/// answers as N still gets the write.
#[tokio::test(start_paused = true)]
async fn a_routed_station_that_became_another_device_gets_no_write() {
    for held in [Held::Device, Held::Path] {
        for replaced in [true, false] {
            let what = format!("{held:?}, replaced {replaced}");
            let (mut lab, device) = placed().await;
            if replaced {
                stop(vec![lab.servers.remove(1)]).await;
                let other = server(lab.three.port(6), N + 1, "other").await;
                lab.servers.push(other);
            }
            let wrote = waited((&lab, &device), held, || {
                lab.near.i_am_from(254, Some((3, &mac(6))), N + 1);
            })
            .await;
            if replaced {
                assert!(
                    matches!(&wrote, Err(OpsError::NotConfirmed { at, answer, .. })
                        if (at, answer) == (&on_three(6), &Some(Answer::Is(N + 1)))),
                    "{what}: {wrote:?}"
                );
            } else {
                wrote.unwrap();
            }
            let writes = requests(&lab.sent, WRITE, 254);
            assert_eq!(writes, usize::from(!replaced), "{what}");
            lab.stop().await;
        }
    }
}

/// The same while a watch has the path, for a station that never answered.
/// Its request there is out for one APDU timeout and not for all of the
/// client's four, and the write is next, judged by what was announced in
/// that time. While it asks where the device is, the watch may ask again.
#[tokio::test(start_paused = true)]
async fn a_claim_while_a_watch_has_the_path_is_asked_first() {
    for answers in [true, false] {
        let mut lab = Routed::new(|near| near.port(1)).await;
        let port = lab.near.port(2);
        lab.sent = port.sent();
        let (timeout, retries) = (Duration::from_secs(SETTINGS[0].0), SETTINGS[0].1);
        let config = ClientConfig {
            requests: RequestSettings::new()
                .with_apdu_timeout(timeout)
                .with_apdu_retries(retries),
            ..ClientConfig::default()
        };
        let low = BACnetClient::start(config, port).await.unwrap();
        lab.client = Client::new(Arc::new(low), Arc::new(RequestLimits::new(0)));
        let (lab, device) = placed_in(lab).await;
        let watched = lab.client.watch([Point {
            device: Binding::At(on_three(9)),
            object: ObjectIdentifier::new(ObjectType::ANALOG_INPUT, 1).unwrap(),
            watched: Watched::Object,
        }]);
        let watched = watched.unwrap();
        settle().await;
        let from = Instant::now();
        let (wrote, ()) = tokio::join!(write(&device), async {
            sleep(SECOND / 3).await;
            if answers {
                lab.three.unsilence(7);
            }
            let claimant = if answers { 7 } else { 8 };
            lab.near.i_am_from(254, Some((3, &mac(claimant))), N);
            settle().await;
            let looked = who_is(&lab.sent);
            tokio::time::sleep_until(from + timeout - SECOND).await;
            assert_eq!(who_is(&lab.sent), looked, "it waits");
            tokio::time::sleep_until(from + timeout + SECOND).await;
            assert_eq!(who_is(&lab.sent), looked + 1, "it had its turn");
            assert_eq!(requests(&lab.sent, WRITE, 254), 0);
        });
        if answers {
            let claims = [on_three(6), on_three(7)];
            assert!(
                matches!(&wrote, Err(OpsError::Ambiguous { instance: N, candidates })
                    if *candidates == claims),
                "{wrote:?}"
            );
        } else {
            wrote.unwrap();
        }
        let writes = requests(&lab.sent, WRITE, 254);
        assert_eq!(writes, usize::from(!answers));
        drop(watched);
        lab.stop().await;
    }
}
