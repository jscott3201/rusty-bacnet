//! A second claim to an instance whose handles have a place already, in
//! every order of events in which a write went to the first station unasked
//! (#3268, whose numbers the tests give). An impostor at station 3 answers
//! as device N and claims it alone at first, as the device at station 2 is
//! slow or its I-Am was lost.

use std::sync::Arc;
use std::time::Duration;

use bacnet_client::client::{BACnetClient, ClientConfig};
use bacnet_server::server::BACnetServer;
use bacnet_transport::test_transport::{SendLog, TestTransport};
use bacnet_types::enums::ConfirmedServiceChoice;
use bacnet_types::request_settings::RequestSettings;
use tokio::time::{Instant, sleep};

use super::discover_tests::who_is_frames;
use super::first::Settled;
use super::routed_tests::Routed;
use super::test_bus::{
    Bus, N, at, mac, name_of, past_provisional, requests, server, settle, stop, until_learned,
    who_is,
};
use super::*;
use crate::client::{Client, RESOLVE_WAIT, lock};
use crate::limits::{Overlay, RequestLimits, TogetherError, TogetherOptions};
use crate::write::Priority;

const READ: ConfirmedServiceChoice = ConfirmedServiceChoice::READ_PROPERTY;
const WRITE: ConfirmedServiceChoice = ConfirmedServiceChoice::WRITE_PROPERTY;
const REINITIALIZE: ConfirmedServiceChoice = ConfirmedServiceChoice::REINITIALIZE_DEVICE;

/// A request's timeout in seconds and its retries.
pub(super) const SETTINGS: [(u64, u8); 2] = [(6, 3), (3, 0)];

const SECOND: Duration = Duration::from_secs(1);

pub(super) struct Lab {
    pub(super) bus: Arc<Bus>,
    pub(super) client: Client<TestTransport>,
    pub(super) sent: SendLog,
    pub(super) servers: Vec<BACnetServer<TestTransport>>,
}

impl Lab {
    /// A client that waits so for its answers, the impostor, and the device,
    /// which hears nothing yet.
    pub(super) async fn new((timeout, retries): (u64, u8)) -> Self {
        let bus = Bus::new();
        let port = bus.port(1);
        let sent = port.sent();
        let config = ClientConfig {
            requests: RequestSettings::new()
                .with_apdu_timeout(Duration::from_secs(timeout))
                .with_apdu_retries(retries),
            ..ClientConfig::default()
        };
        let low = BACnetClient::start(config, port).await.unwrap();
        let client = Client::new(Arc::new(low), Arc::new(RequestLimits::new(0)));
        let servers = vec![
            server(bus.port(2), N, "A").await,
            server(bus.port(3), N, "impostor").await,
        ];
        bus.silence(2);
        settle().await;
        Self {
            bus,
            client,
            sent,
            servers,
        }
    }

    /// A handle placed on the impostor's lone claim.
    pub(super) async fn placed(&self) -> Device<TestTransport> {
        let device = self.client.device(N).await.unwrap();
        assert_eq!(device.address(), at(3));
        device
    }

    /// The device claims its instance, and answers from now on.
    pub(super) fn claims(&self) {
        self.bus.unsilence(2);
        self.bus.i_am(2, N);
    }

    /// More announcements at once than the client's channel of device events
    /// holds, none of them for N.
    pub(super) fn burst(&self) {
        for station in 100..200 {
            self.bus.i_am(station, 2_000 + u32::from(station));
        }
    }

    /// Another request holds station `n`'s turn.
    pub(super) async fn busy(&self, n: u8) -> crate::limits::Turn {
        self.client.limits().turn(&at(n)).await.unwrap()
    }

    /// The changes sent to station `n`.
    pub(super) fn changes(&self, n: u8) -> usize {
        let services = [WRITE, REINITIALIZE];
        services
            .map(|service| requests(&self.sent, service, n))
            .iter()
            .sum()
    }

    /// The Who-Is requests and questions sent.
    pub(super) fn asked(&self) -> usize {
        let questions = [2, 3, 4, 5].map(|n| requests(&self.sent, READ, n));
        who_is(&self.sent) + questions.iter().sum::<usize>()
    }

    pub(super) async fn stop(self) {
        stop(self.servers).await;
    }
}

pub(super) async fn write(device: &Device<TestTransport>) -> Result<(), OpsError> {
    device.write("ai:1 oos", "true", None).await.map(drop)
}

/// Whether `result` names the claims at `stations` as the choice left open.
#[track_caller]
pub(super) fn ambiguous<R: std::fmt::Debug>(
    result: Result<R, OpsError>,
    stations: &[u8],
    what: &str,
) {
    let named: Vec<DeviceAddress> = stations.iter().map(|n| at(*n)).collect();
    assert!(
        matches!(&result, Err(OpsError::Ambiguous { instance: N, candidates })
            if *candidates == named),
        "{what}: {result:?}"
    );
}

/// Order 1: the device's claim comes while the impostor is asked, which
/// takes long as another request has its turn, or as the question was lost
/// once. The handle is placed, and no write goes there, in the window or
/// after it.
#[tokio::test(start_paused = true)]
async fn a_claim_while_the_first_is_asked_contests_the_place() {
    for requests in SETTINGS {
        for (lost, later) in [(false, false), (false, true), (true, false), (true, true)] {
            if lost && requests.1 == 0 {
                continue;
            }
            let what = format!("{requests:?}, lost {lost}, later {later}");
            let lab = Lab::new(requests).await;
            let busy = if lost {
                lab.bus.lose(3, 1);
                None
            } else {
                Some(lab.busy(3).await)
            };
            let (device, ()) = tokio::join!(lab.placed(), async {
                sleep(SECOND).await;
                lab.claims();
                sleep(SECOND).await;
                drop(busy);
            });
            if later {
                past_provisional().await;
            }
            ambiguous(write(&device).await, &[2, 3], &what);
            // A new handle isn't placed there either.
            ambiguous(lab.client.device(N).await, &[2, 3], &what);
            assert_eq!(lab.changes(3), 0, "{what}");
            lab.stop().await;
        }
    }
}

/// Order 2: a burst of announcements while the answers are awaited. With
/// the impostor's answer in already it doesn't end the wait, so the
/// device's answer 200 ms after the burst is heard; one the burst hid is
/// found in the table, and ends the wait. With no second claim the wait is
/// as long as without a burst.
#[tokio::test(start_paused = true)]
async fn a_burst_ends_no_wait_for_a_second_answer() {
    #[derive(Debug, Clone, Copy, PartialEq)]
    enum Second {
        After,
        Within,
        Never,
    }
    for requests in SETTINGS {
        for second in [Second::After, Second::Within, Second::Never] {
            let what = format!("{requests:?}, second {second:?}");
            let lab = Lab::new(requests).await;
            let from = Instant::now();
            let (placed, ()) = tokio::join!(lab.client.device(N), async {
                settle().await;
                if second == Second::Within {
                    lab.claims();
                }
                lab.burst();
                sleep(Duration::from_millis(200)).await;
                if second == Second::After {
                    lab.claims();
                }
            });
            let took = from.elapsed();
            assert_eq!(who_is(&lab.sent), 1, "{what}");
            if second == Second::Never {
                let device = placed.unwrap();
                assert!(took >= super::resolve::SETTLE, "{what}: {took:?}");
                write(&device).await.unwrap();
                assert_eq!(lab.changes(3), 1, "{what}");
            } else {
                ambiguous(placed, &[2, 3], &what);
                assert!(took < super::resolve::SETTLE, "{what}: {took:?}");
            }
            lab.stop().await;
        }
    }
}

/// Order 3: the claim goes under in a burst in the window, and the client
/// looks only after it: the table has the claim, so the write asks. A burst
/// with no such claim contests nothing by then, and nothing is asked; nor
/// does a claim after the window, once the client saw that it was over,
/// though a burst hides it.
#[tokio::test(start_paused = true)]
async fn a_burst_noticed_after_the_window_is_judged_by_the_table() {
    for requests in SETTINGS {
        for claim in ["in the window", "none", "after it"] {
            let what = format!("{requests:?}, claim {claim}");
            let lab = Lab::new(requests).await;
            let device = lab.placed().await;
            if claim == "in the window" {
                lab.claims();
            }
            if claim != "after it" {
                lab.burst();
            }
            past_provisional().await;
            let asked = lab.asked();
            if claim == "after it" {
                write(&device).await.unwrap();
                lab.claims();
                lab.burst();
                settle().await;
            }
            let wrote = write(&device).await;
            if claim == "in the window" {
                ambiguous(wrote, &[2, 3], &what);
                assert_eq!(lab.changes(3), 0, "{what}");
            } else {
                wrote.unwrap();
                assert_eq!(lab.asked(), asked, "{what}");
            }
            lab.stop().await;
        }
    }
}

/// So a network with constant bursts doesn't have every write ask: ten a
/// minute apart, each after 100 announcements of other devices, cost the
/// one Who-Is and the one question of the handle's placement.
#[tokio::test(start_paused = true)]
async fn writes_among_steady_bursts_ask_nothing_more() {
    for requests in SETTINGS {
        let lab = Lab::new(requests).await;
        let device = lab.placed().await;
        for written in 1..=10 {
            sleep(Duration::from_secs(60)).await;
            lab.burst();
            settle().await;
            write(&device).await.unwrap();
            assert_eq!(lab.changes(3), written);
        }
        assert_eq!(lab.asked(), 2, "{requests:?}");
        lab.stop().await;
    }
}

/// Order 4: a thread that has taken the claim's event, and hasn't judged
/// the place yet as another one has that locked, lets no other caller by:
/// it would find no event, and write.
#[tokio::test(start_paused = true)]
async fn nobody_passes_between_an_event_and_its_judgement() {
    let lab = Lab::new(SETTINGS[1]).await;
    let device = lab.placed().await;
    let Pin::Follows { at: place, .. } = &device.pin else {
        panic!("it follows");
    };
    lab.client.sweep();
    lab.claims();
    settle().await;
    let judged = std::thread::scope(|threads| {
        let held = lock(place);
        let (done, passed) = std::sync::mpsc::channel();
        for _ in 0..2 {
            let (client, done) = (&lab.client, done.clone());
            threads.spawn(move || {
                client.sweep();
                done.send(()).unwrap();
            });
        }
        // One of them has the event and waits for the place; the other, with
        // nothing to take, would be done at once.
        let one = passed.recv_timeout(Duration::from_millis(200));
        assert!(one.is_err(), "a caller went by the event being judged");
        drop(held);
        passed.recv().unwrap();
        let confirmed = lock(place).confirmed;
        // The channel stays until the other one is done too.
        passed.recv().unwrap();
        confirmed
    });
    assert!(!judged, "judged before any caller goes on");
    ambiguous(write(&device).await, &[2, 3], "after it");
    lab.stop().await;
}

/// A change by a handle, however it ends.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Change {
    Write,
    Relinquish,
    Validate,
    Activate,
}

impl Change {
    pub(super) const ALL: [Self; 4] = [
        Self::Write,
        Self::Relinquish,
        Self::Validate,
        Self::Activate,
    ];

    pub(super) async fn by(self, device: &Device<TestTransport>) -> Result<(), OpsError> {
        match self {
            Self::Write => write(device).await,
            Self::Relinquish => {
                let priority = Priority::new(8).unwrap();
                device.relinquish("ao:1", priority).await.map(drop)
            }
            Self::Validate => device.validate_sc_port("network-port:1").await.map(drop),
            Self::Activate => device.activate_changes(None).await.map(drop),
        }
    }
}

/// Order 5: the claim comes while a change waits for the impostor's turn.
/// It gives the turn back and asks: with the device's answer nothing is
/// sent. A claim nobody answers for costs the question, and the change goes
/// out, once.
#[tokio::test(start_paused = true)]
async fn a_claim_while_a_change_waits_for_its_turn_is_asked_first() {
    for requests in SETTINGS {
        for change in Change::ALL {
            for answers in [true, false] {
                let what = format!("{requests:?}, {change:?}, answers {answers}");
                let lab = Lab::new(requests).await;
                let device = lab.placed().await;
                let busy = lab.busy(3).await;
                let (ended, ()) = tokio::join!(change.by(&device), async {
                    sleep(SECOND).await;
                    match answers {
                        true => lab.claims(),
                        false => lab.bus.i_am(4, N),
                    }
                    sleep(SECOND).await;
                    assert_eq!(lab.changes(3), 0, "{what}");
                    drop(busy);
                });
                if answers {
                    ambiguous(ended, &[2, 3], &what);
                }
                assert_eq!(lab.changes(3), usize::from(!answers), "{what}");
                assert_eq!(who_is(&lab.sent), 2, "{what}");
                lab.stop().await;
            }
        }
    }
}

/// With a new claim in each of its two waits a change ends there: nothing
/// is sent, it asked again once, the turn is free, and the next one goes
/// once nothing claims the instance any more.
#[tokio::test(start_paused = true)]
async fn steady_claims_end_a_change_at_its_second_turn() {
    for requests in SETTINGS {
        for change in Change::ALL {
            let what = format!("{requests:?}, {change:?}");
            let lab = Lab::new(requests).await;
            let device = lab.placed().await;
            let busy = lab.busy(3).await;
            let (ended, ()) = tokio::join!(change.by(&device), async {
                sleep(SECOND).await;
                lab.bus.i_am(4, N);
                sleep(SECOND).await;
                drop(busy);
                // The change gave the turn back, and asks station 4, which
                // stays silent.
                let busy = lab.busy(3).await;
                // Its silence and the answers to the Who-Is before it are
                // over, and the window of the new placement is open.
                let silence = Duration::from_secs(requests.0) * (u32::from(requests.1) + 1);
                sleep(silence + SECOND).await;
                assert_eq!(
                    super::test_bus::requests(&lab.sent, READ, 4),
                    usize::from(requests.1) + 1
                );
                lab.bus.i_am(5, N);
                sleep(SECOND).await;
                drop(busy);
            });
            ambiguous(ended, &[3, 5], &what);
            assert_eq!(lab.changes(3), 0, "{what}");
            assert_eq!(who_is(&lab.sent), 2, "{what}");
            assert_eq!(
                lab.client.limits().gate(&at(3)).available_permits(),
                1,
                "{what}"
            );
            let _ = change.by(&device).await;
            assert_eq!(lab.changes(3), 1, "{what}");
            lab.stop().await;
        }
    }
}

/// A burst in each of its waits, with no claim in the table, asks again
/// once and ends no change: there is no second station to name.
#[tokio::test(start_paused = true)]
async fn steady_bursts_end_no_change() {
    for requests in SETTINGS {
        for change in Change::ALL {
            let what = format!("{requests:?}, {change:?}");
            let lab = Lab::new(requests).await;
            let device = lab.placed().await;
            let busy = lab.busy(3).await;
            tokio::join!(
                async {
                    let _ = change.by(&device).await;
                },
                async {
                    sleep(SECOND).await;
                    lab.burst();
                    sleep(SECOND).await;
                    drop(busy);
                    let busy = lab.busy(3).await;
                    sleep(SECOND).await;
                    lab.burst();
                    sleep(SECOND).await;
                    assert_eq!(lab.changes(3), 0, "{what}");
                    drop(busy);
                }
            );
            assert_eq!(lab.changes(3), 1, "{what}");
            assert_eq!(who_is(&lab.sent), 2, "{what}");
            lab.stop().await;
        }
    }
}

/// A read through another handle moves the place while a change waits for
/// its turn at the old address: the change goes to the new one.
#[tokio::test(start_paused = true)]
async fn a_change_whose_place_moved_while_it_waited_goes_there() {
    let lab = Lab::new(SETTINGS[1]).await;
    let device = lab.placed().await;
    past_provisional().await;
    // Station 3 is another device now, and N answers at station 2.
    let busy = lab.busy(3).await;
    let ((), ()) = tokio::join!(async { write(&device).await.unwrap() }, async {
        settle().await;
        lab.claims();
        sleep(QUIET).await;
        let key = lab.client.key(None, N);
        let Pin::Follows { at: place, .. } = &device.pin else {
            panic!("it follows");
        };
        lab.client.move_to(key, place, &at(3), at(2));
        drop(busy);
    });
    assert_eq!((lab.changes(3), lab.changes(2)), (0, 1));
    lab.stop().await;
}

fn longest() -> TogetherOptions {
    TogetherOptions::new().with_longest(Duration::from_secs(120))
}

/// Order 1 inside [`Device::together`] (#3231), with the device's own turn
/// held by others kept together: whether it answers as N can't be asked, so
/// the write fails as held back and nothing goes to the impostor. Asked
/// once they are done, the instance is ambiguous.
#[tokio::test(start_paused = true)]
async fn a_claim_that_cannot_be_asked_inside_together_sends_nothing() {
    for requests in SETTINGS {
        let what = format!("{requests:?}");
        let lab = Lab::new(requests).await;
        lab.bus.unsilence(2);
        let (here, other) = (
            lab.client.device(at(3)).await.unwrap(),
            lab.client.device(at(2)).await.unwrap(),
        );
        let holding = other.together(longest(), async {
            name_of(&other).await.unwrap();
            lab.bus.silence(2);
            sleep(Duration::from_secs(60)).await;
        });
        let asking = here.together(longest(), async {
            settle().await;
            // A second between two requests, from the last that went on: the
            // Who-Is goes at 1 s, and the claim comes while the question
            // waits for its place at 2 s.
            lab.client.limits().set_overlay(Some(&Overlay {
                global: 1,
                network: 0,
                rates: Vec::new(),
            }));
            let (device, ()) = tokio::join!(lab.placed(), async {
                sleep(3 * SECOND / 2).await;
                lab.claims();
            });
            let error = write(&device).await.unwrap_err();
            assert!(
                matches!(error, OpsError::Together(TogetherError::GateHeld)),
                "{what}: {error:?}"
            );
            device
        });
        let ((), device) = tokio::join!(holding, asking);
        assert_eq!(lab.changes(3), 0, "{what}");
        ambiguous(write(&device).await, &[2, 3], &what);
        assert_eq!(lab.changes(3), 0, "{what}");
        lab.stop().await;
    }
}

/// Order 5 inside [`Device::together`]: the unit keeps its device's gate
/// while the other claim is asked, so nothing waits for itself, and other
/// requests stay out until it ends.
#[tokio::test(start_paused = true)]
async fn a_change_inside_together_asks_and_goes_on() {
    for requests in SETTINGS {
        for answers in [true, false] {
            let what = format!("{requests:?}, answers {answers}");
            let lab = Lab::new(requests).await;
            let device = lab.placed().await;
            let busy = lab.busy(3).await;
            let unit = device.together(longest(), async {
                let ended = write(&device).await;
                (ended, lab.client.limits().gate(&at(3)).available_permits())
            });
            let ((ended, free), ()) = tokio::join!(unit, async {
                sleep(SECOND).await;
                match answers {
                    true => lab.claims(),
                    false => lab.bus.i_am(4, N),
                }
                sleep(SECOND).await;
                drop(busy);
            });
            match answers {
                true => ambiguous(ended, &[2, 3], &what),
                false => ended.unwrap(),
            }
            assert_eq!(free, 0, "{what}: the unit keeps the gate");
            assert_eq!(lab.changes(3), usize::from(!answers), "{what}");
            lab.stop().await;
        }
    }
}

/// A lone device is placed and written with one Who-Is, one question and
/// the write, in the window and after it; and a claim after the window is
/// none of the place's business: no write or handle asks.
#[tokio::test(start_paused = true)]
async fn a_lone_device_costs_one_question() {
    for requests in SETTINGS {
        let lab = Lab::new(requests).await;
        let device = lab.placed().await;
        write(&device).await.unwrap();
        past_provisional().await;
        write(&device).await.unwrap();
        lab.claims();
        settle().await;
        write(&device).await.unwrap();
        assert_eq!(lab.placed().await.address(), at(3));
        assert_eq!((lab.asked(), lab.changes(3)), (2, 3), "{requests:?}");
        assert_eq!(super::test_bus::requests(&lab.sent, READ, 3), 1);
        lab.stop().await;
    }
}

/// A place given by a row the application registered is contested by no
/// claim: its word stands, whatever is announced while a write waits.
#[tokio::test(start_paused = true)]
async fn a_registered_device_is_judged_by_no_claim() {
    let lab = Lab::new(SETTINGS[1]).await;
    let low = lab.client.low_level();
    low.add_device(N, &mac(3)).await.unwrap();
    let device = lab.placed().await;
    let asked = lab.asked();
    let busy = lab.busy(3).await;
    tokio::join!(async { write(&device).await.unwrap() }, async {
        sleep(SECOND).await;
        lab.claims();
        lab.burst();
        sleep(SECOND).await;
        drop(busy);
    });
    assert_eq!((lab.asked(), lab.changes(3)), (asked, 1));
    lab.stop().await;
}

/// A handle pinned to its address is judged by no claim.
#[tokio::test(start_paused = true)]
async fn a_pinned_handle_asks_nothing() {
    let lab = Lab::new(SETTINGS[1]).await;
    let device = lab.client.device(at(3)).await.unwrap();
    let busy = lab.busy(3).await;
    tokio::join!(async { write(&device).await.unwrap() }, async {
        sleep(SECOND).await;
        lab.claims();
        lab.burst();
        sleep(SECOND).await;
        drop(busy);
    });
    assert_eq!((lab.asked(), lab.changes(3)), (0, 1));
    lab.stop().await;
}

/// The follow table dropped the handles' place, as it does to make room: no
/// event finds it, but the write reads the table itself, asks, and enters
/// it again.
#[tokio::test(start_paused = true)]
async fn a_place_the_follow_table_dropped_is_judged_too() {
    for answers in [true, false] {
        let lab = Lab::new(SETTINGS[1]).await;
        let device = lab.placed().await;
        lock(&lab.client.shared.follows).clear();
        match answers {
            true => lab.claims(),
            false => lab.bus.i_am(4, N),
        }
        settle().await;
        // Asked before the write waits for its turn.
        let (busy, looked) = (lab.busy(3).await, who_is(&lab.sent));
        let (wrote, ()) = tokio::join!(write(&device), async {
            settle().await;
            assert_eq!(who_is(&lab.sent), looked + 1, "answers {answers}");
            drop(busy);
        });
        match answers {
            true => ambiguous(wrote, &[2, 3], "answers"),
            false => wrote.unwrap(),
        }
        assert_eq!(lab.changes(3), usize::from(!answers));
        let (asked, key) = (lab.asked(), lab.client.key(None, N));
        assert!(lab.client.live_place(key).is_some());
        if !answers {
            write(&device).await.unwrap();
            assert_eq!(lab.asked(), asked, "asked again");
        }
        lab.stop().await;
    }
}

/// A watch hub's place is placed by the same rule: the device claims N
/// while the hub asks the two claims it found, so a handle doesn't join the
/// place, but asks.
#[tokio::test(start_paused = true)]
async fn a_claim_while_a_hub_asks_contests_its_place() {
    let lab = Lab::new(SETTINGS[1]).await;
    lab.bus.i_am(3, N);
    settle().await;
    let key = lab.client.key(None, N);
    let place = lab.client.follow_place(key).unwrap();
    // Nobody answers there, for three seconds.
    lab.bus.i_am(4, N);
    settle().await;
    let here = at(3);
    let (settled, ()) = tokio::join!(lab.client.settle_place(key, &here), async {
        sleep(SECOND).await;
        lab.claims();
    });
    assert_eq!(settled, Settled::Here);
    assert!(!lock(&place).confirmed);
    ambiguous(lab.client.device(N).await, &[2, 3], "a handle");
    lab.stop().await;
}

/// A read moves the handles in the window of their placement, and a third
/// station claims the instance while the move is asked about: the claim
/// contests the new place too.
#[tokio::test(start_paused = true)]
async fn a_claim_during_a_move_in_the_window_contests_the_new_place() {
    for claimed in [true, false] {
        let mut lab = Lab::new(SETTINGS[1]).await;
        lab.servers.push(server(lab.bus.port(4), N, "third").await);
        lab.bus.silence(4);
        let device = lab.placed().await;
        // Station 3 turns out to be another device, and N answers at 2.
        let gone = lab.servers.remove(1);
        stop(vec![gone]).await;
        lab.servers
            .push(server(lab.bus.port(3), N + 1, "other").await);
        lab.bus.i_am(3, N + 1);
        lab.claims();
        settle().await;
        let busy = lab.busy(2).await;
        let (name, ()) = tokio::join!(name_of(&device), async {
            sleep(SECOND).await;
            if claimed {
                lab.bus.unsilence(4);
                lab.bus.i_am(4, N);
            }
            settle().await;
            drop(busy);
        });
        assert_eq!((name.unwrap().as_str(), device.address()), ("A", at(2)));
        let asked = who_is(&lab.sent);
        let wrote = write(&device).await;
        if claimed {
            ambiguous(wrote, &[2, 4], "a third claim");
        } else {
            wrote.unwrap();
            assert_eq!(who_is(&lab.sent), asked, "asked again");
        }
        assert_eq!(lab.changes(2), usize::from(!claimed));
        lab.stop().await;
    }
}

/// A handle named on a network is contested by claims on that network
/// alone: the same instance on another one is another device.
#[tokio::test(start_paused = true)]
async fn only_a_claim_on_its_network_contests_a_named_place() {
    for (network, asks) in [(7, false), (3, true)] {
        let lab = Routed::new(|near| near.port(1)).await;
        let device = lab.client.device("3:1001").await.unwrap();
        assert_eq!(device.address(), DeviceAddress::new(3, &mac(6)).unwrap());
        let looked = who_is_frames(&lab.sent).len();
        // Nobody answers there.
        lab.near.i_am_from(254, Some((network, &mac(9))), N);
        settle().await;
        write(&device).await.unwrap();
        let more = who_is_frames(&lab.sent).len() - looked;
        assert_eq!(more, usize::from(asks), "network {network}");
        lab.stop().await;
    }
}

/// A handle named on the client's own network before it knows the number
/// is placed at a routed address, which is a local one once the number is
/// known: its own announcement there is no other claim, one at another
/// local station is.
#[tokio::test(start_paused = true)]
async fn a_place_is_judged_by_its_network_as_known_now() {
    for (station, asks) in [(2, false), (9, true)] {
        let mut lab = Routed::new(|near| near.numbered_port(1)).await;
        lab.servers
            .push(server(lab.near.port(2), 2002, "near").await);
        lab.near.i_am_from(254, Some((1, &mac(2))), 2002);
        settle().await;
        let low = lab.client.low_level();
        low.what_is_network_number(None).await.unwrap();
        // The question's answers are taken for some 15 s: the placement,
        // which gives its own three, ends just before.
        sleep(Duration::from_millis(11_500)).await;
        let device = lab.client.device("1:2002").await.unwrap();
        assert_eq!(device.address(), DeviceAddress::new(1, &mac(2)).unwrap());
        let placed = Instant::now();
        until_learned(low).await;
        assert_eq!(device.address(), at(2));
        assert!(placed.elapsed() < RESOLVE_WAIT, "the window is open");
        lab.sent.clear();
        lab.near.i_am(station, 2002);
        settle().await;
        write(&device).await.unwrap();
        let more = who_is_frames(&lab.sent).len();
        assert_eq!(more, usize::from(asks), "station {station}");
        lab.stop().await;
    }
}
