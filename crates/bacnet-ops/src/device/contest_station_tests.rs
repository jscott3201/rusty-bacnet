//! The station of a handle's place turns out to be another device while a
//! change waits for its turn there (#3268): station 3, where N was placed,
//! announces itself as another instance. In the window of the placement and
//! long after it, the change asks first, and none goes to another device.

use std::time::Duration;

use bacnet_types::enums::{ConfirmedServiceChoice, RejectReason};
use tokio::time::sleep;

use super::contest_tests::{Change, Lab, SETTINGS, write};
use super::test_bus::failure::Failure;
use super::test_bus::{N, at, past_provisional, requests, server, settle, stop, who_is};
use super::*;

const READ: ConfirmedServiceChoice = ConfirmedServiceChoice::READ_PROPERTY;
const SECOND: Duration = Duration::from_secs(1);

/// The device that station 3 names itself.
const OTHER: u32 = N + 1;

/// Assert that `result` says that nothing went to station 3, which gave
/// `answer`, and that N is at `candidate`; the error's text.
#[track_caller]
fn refused<R: std::fmt::Debug>(
    result: Result<R, OpsError>,
    answer: Answer,
    candidate: Option<u8>,
    what: &str,
) -> String {
    let error = result.unwrap_err();
    assert!(
        matches!(&error, OpsError::NotConfirmed {
            instance: N, at: held, candidate: other, answer: Some(gave), ..
        } if (held, gave, other) == (&at(3), &answer, &candidate.map(at))),
        "{what}: {error:?}"
    );
    error.to_string()
}

/// Another device took station 3's address over, and announces itself while
/// a change for N waits: it is asked, and gets nothing, whether N itself is
/// quiet or announces its new address too, in the window or after it.
#[tokio::test(start_paused = true)]
async fn a_station_that_became_another_device_gets_no_change() {
    for change in Change::ALL {
        for (over, moved) in [(false, false), (true, false), (false, true), (true, true)] {
            let what = format!("{change:?}, over {over}, moved {moved}");
            let mut lab = Lab::new(SETTINGS[1]).await;
            let device = lab.placed().await;
            stop(vec![lab.servers.remove(1)]).await;
            let other = server(lab.bus.port(3), OTHER, "other").await;
            lab.servers.push(other);
            if over {
                past_provisional().await;
            }
            let busy = lab.busy(3).await;
            let (ended, ()) = tokio::join!(change.by(&device), async {
                sleep(SECOND).await;
                lab.bus.i_am(3, OTHER);
                if moved {
                    lab.claims();
                }
                sleep(SECOND).await;
                drop(busy);
            });
            refused(ended, Answer::Is(OTHER), moved.then_some(2), &what);
            assert_eq!((lab.changes(3), lab.changes(2)), (0, 0), "{what}");
            lab.stop().await;
        }
    }
}

/// Station 3 answers as N, but announces itself as another device in each
/// of a change's two waits: it is asked once, and the change ends there,
/// with nothing sent and the turn free. With one announcement only the
/// change goes.
#[tokio::test(start_paused = true)]
async fn a_station_that_keeps_announcing_another_device_ends_the_change() {
    for change in Change::ALL {
        for twice in [false, true] {
            let what = format!("{change:?}, twice {twice}");
            let lab = Lab::new(SETTINGS[1]).await;
            let device = lab.placed().await;
            past_provisional().await;
            let asked = requests(&lab.sent, READ, 3);
            let busy = lab.busy(3).await;
            let (ended, ()) = tokio::join!(change.by(&device), async {
                sleep(SECOND).await;
                lab.bus.i_am(3, OTHER);
                sleep(SECOND).await;
                drop(busy);
                // After the turn that the change gave back, and after the
                // question of which device answers.
                let given_back = lab.busy(3).await;
                settle().await;
                drop(given_back);
                let busy = lab.busy(3).await;
                assert_eq!(requests(&lab.sent, READ, 3), asked + 1, "{what}");
                sleep(SECOND).await;
                if twice {
                    lab.bus.i_am(3, OTHER);
                }
                sleep(SECOND).await;
                assert_eq!(lab.changes(3), 0, "{what}");
                drop(busy);
            });
            assert_eq!(lab.changes(3), usize::from(!twice), "{what}");
            if twice {
                let text = refused(ended, Answer::Announced(OTHER), None, &what);
                assert!(
                    text.contains("while the write waited for its turn, it announced itself"),
                    "{text}"
                );
            }
            assert_eq!(requests(&lab.sent, READ, 3), asked + 1, "{what}");
            let free = lab.client.limits().gate(&at(3)).available_permits();
            assert_eq!(free, 1, "{what}");
            lab.stop().await;
        }
    }
}

/// A device whose row names another instance, and that turns the question of
/// its name away, can be written: its answer says nothing against it, and a
/// write that waits for its turn asks no more than one that doesn't. Only
/// another announcement is news.
#[tokio::test(start_paused = true)]
async fn a_device_that_does_not_name_itself_is_written_after_a_wait() {
    let reject = Failure::Reject(RejectReason::OTHER);
    for how in [Failure::UNKNOWN_OBJECT, reject, Failure::BUSY] {
        let lab = Lab::new(SETTINGS[1]).await;
        let device = lab.placed().await;
        past_provisional().await;
        lab.bus.unnamed(3, Some(how));
        lab.bus.i_am(3, OTHER);
        settle().await;
        // The first one learns that it turns the wildcard away.
        write(&device).await.unwrap();
        let mut costs = Vec::new();
        for (written, waits) in [(2, false), (3, true)] {
            let asked = lab.asked();
            let busy = lab.busy(3).await;
            let (wrote, ()) = tokio::join!(write(&device), async {
                if !waits {
                    drop(busy);
                    return;
                }
                // Behind it: the question, and then the write.
                settle().await;
                drop(busy);
                let busy = lab.busy(3).await;
                sleep(SECOND).await;
                assert_eq!(lab.changes(3), written - 1);
                drop(busy);
            });
            wrote.unwrap();
            assert_eq!(lab.changes(3), written, "{how:?}, waits {waits}");
            costs.push(lab.asked() - asked);
        }
        assert_eq!(costs[0], costs[1], "{how:?}");
        lab.stop().await;
    }
}

/// An announcement as another device that comes while the question which one
/// it is waits is news once the change's turn comes, as the device may have
/// answered before it: the change asks again. This one turns the question
/// away each time, so it is written.
#[tokio::test(start_paused = true)]
async fn an_announcement_while_the_question_is_out_is_asked_about() {
    let lab = Lab::new(SETTINGS[1]).await;
    let device = lab.placed().await;
    past_provisional().await;
    lab.bus.unnamed(3, Some(Failure::UNKNOWN_OBJECT));
    lab.bus.i_am(3, OTHER);
    settle().await;
    let mut costs = Vec::new();
    for (written, news) in [(1, false), (2, false), (3, true)] {
        let asked = lab.asked();
        let busy = lab.busy(3).await;
        let (wrote, ()) = tokio::join!(write(&device), async {
            sleep(SECOND).await;
            assert_eq!(lab.asked(), asked, "the question waits");
            if news {
                lab.bus.i_am(3, OTHER);
                settle().await;
            }
            drop(busy);
        });
        wrote.unwrap();
        assert_eq!(lab.changes(3), written);
        costs.push(lab.asked() - asked);
    }
    // The first question after an announcement is by the wildcard and then by
    // the instance, and by the instance alone after that.
    assert_eq!(costs, [2, 1, 1 + 2]);
    lab.stop().await;
}

/// What says nothing against station 3 while a change waits asks nothing
/// more: N announced there again, however often, and the discovery table
/// cleared, as an absent row names no other device.
#[tokio::test(start_paused = true)]
async fn a_repeated_announcement_or_a_lost_row_is_no_news() {
    for change in Change::ALL {
        for cleared in [false, true] {
            let what = format!("{change:?}, cleared {cleared}");
            let lab = Lab::new(SETTINGS[1]).await;
            let device = lab.placed().await;
            past_provisional().await;
            let asked = lab.asked();
            let busy = lab.busy(3).await;
            tokio::join!(
                async {
                    let _ = change.by(&device).await;
                },
                async {
                    for _ in 0..10 {
                        sleep(SECOND).await;
                        lab.bus.i_am(3, N);
                    }
                    if cleared {
                        lab.client.low_level().clear_devices().await;
                    }
                    settle().await;
                    assert_eq!(lab.changes(3), 0, "{what}");
                    drop(busy);
                }
            );
            assert_eq!((lab.asked(), lab.changes(3)), (asked, 1), "{what}");
            assert_eq!(who_is(&lab.sent), 1, "{what}");
            lab.stop().await;
        }
    }
}
