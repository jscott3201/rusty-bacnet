//! Who goes next among the hubs' requests (#3188): those to devices that
//! answer, to devices in doubt and for what is silent take turns, and as the
//! wait of one that may not be answered is over, the next one's begins.

use super::super::unit_tests::{Log, SECOND, ms};
use super::super::*;
use super::doubt_tests::{DOUBT, LIVE, SILENT, hub_ask, hubs};
use super::tests::{log_of, nothing_left, sends, there};

/// An application that reads device 1 without a pause, which answers each
/// read after `answer`, until it is stopped.
fn reads(limits: &Arc<RequestLimits>, answer: Duration) -> tokio::task::JoinHandle<()> {
    let limits = Arc::clone(limits);
    tokio::spawn(async move {
        loop {
            let turn = limits.turn(&there(1)).await.unwrap();
            sends(&turn, answer, true).await;
        }
    })
}

/// Polls of a device that answers, without a pause, until they are stopped.
fn polls(limits: &Arc<RequestLimits>, log: &Log) -> tokio::task::JoinHandle<()> {
    let (limits, log) = (Arc::clone(limits), log.clone());
    tokio::spawn(async move {
        loop {
            hub_ask(&limits, &log, (&there(30), LIVE), "live", ms(100)).await;
        }
    })
}

/// A unit has the gate of `device` until `time` from now, and sends nothing.
async fn holds(limits: &Arc<RequestLimits>, device: u32, time: Duration) {
    let (limits, device) = (Arc::clone(limits), there(device));
    tokio::spawn(async move {
        let unit = async {
            drop(limits.turn(&device).await.unwrap());
            tokio::time::sleep(time).await;
        };
        limits.together(&device, 60 * SECOND, unit).await;
    });
    tokio::task::yield_now().await;
}

/// Beside an application whose requests take longer than the wait after one
/// that may not be answered, that wait is always over. One to a device that
/// answers goes after each of those all the same. Among them one in doubt
/// goes after each silent one, and the other way round, one in doubt first
/// as neither went yet. Each kind goes in the order its requests came.
#[tokio::test(start_paused = true)]
async fn the_kinds_of_a_watch_take_turns() {
    let limits = Arc::new(RequestLimits::new(0));
    let log = Log::new();
    let app = reads(&limits, 10 * SECOND);
    tokio::task::yield_now().await;
    for (kind, name, asks) in [
        (1, "silent", SILENT),
        (2, "live", LIVE),
        (3, "doubt", DOUBT),
    ] {
        for n in 1..=3 {
            let to = (10 * kind + n, asks);
            hubs(&limits, &log, to, &format!("{name} {n}"), SECOND).await;
        }
    }
    tokio::time::sleep(120 * SECOND).await;
    app.abort();
    let _ = app.await;
    let order = [
        "doubt 1", "live 1", "silent 1", "live 2", "doubt 2", "live 3", "silent 2", "doubt 3",
        "silent 3",
    ];
    // One of the application's between each two.
    let each = (0..).map(|n| 10_000 + 11_000 * n);
    let expected: Vec<_> = order.into_iter().zip(each).collect();
    assert_eq!(log.all(), log_of(&expected));
    nothing_left(&limits);
}

/// Without an application the others use the wait, and as it ends one in
/// doubt goes and one for what is silent after the next, in turn. The wait
/// is that of the one that went.
#[tokio::test(start_paused = true)]
async fn doubt_and_silence_take_turns_as_each_wait_ends() {
    let limits = Arc::new(RequestLimits::new(0));
    let log = Log::new();
    for n in 1..=3 {
        hubs(
            &limits,
            &log,
            (10 + n, SILENT),
            &format!("silent {n}"),
            SECOND,
        )
        .await;
    }
    for n in 1..=3 {
        hubs(
            &limits,
            &log,
            (20 + n, DOUBT),
            &format!("doubt {n}"),
            2 * SECOND,
        )
        .await;
    }
    let polls = polls(&limits, &log);
    tokio::time::sleep(50 * SECOND).await;
    polls.abort();
    let _ = polls.await;
    let mut asks = log.all();
    asks.retain(|(name, _)| name != "live");
    let expected = [
        ("silent 1", 0),
        ("doubt 1", 4_000),
        ("silent 2", 12_000),
        ("doubt 2", 16_000),
        ("silent 3", 24_000),
        ("doubt 3", 28_000),
    ];
    assert_eq!(asks, log_of(&expected));
    // They have the rest of the time.
    assert_eq!(log.when("live").len(), (50 - 9) * 10);
    nothing_left(&limits);
}

/// Six silent devices are due while units have their gates. As one's wait is
/// over the next one's begins, though the first hasn't gone: so only as many
/// go in a row as waits ended until the gates are free, and not all six. The
/// others wait for the time that those took, three times over. Each wait is
/// as long as the last request that went unanswered says.
#[tokio::test(start_paused = true)]
async fn one_wait_makes_one_due() {
    for out in [1, 2] {
        let limits = Arc::new(RequestLimits::new(0));
        let log = Log::new();
        let one = out * SECOND;
        hub_ask(&limits, &log, (&there(1), SILENT), "lost", one).await;
        for n in 1..=6 {
            holds(&limits, 10 + n, out * ms(9_500)).await;
            hubs(&limits, &log, (10 + n, SILENT), &format!("{n}"), one).await;
        }
        tokio::time::sleep(60 * one).await;
        // Their waits ended after 4, 7 and 10 times as long.
        let expected = [("lost", 0), ("1", 10_500), ("2", 11_500), ("3", 12_500)];
        let expected = expected.map(|(name, at)| (name, u128::from(out) * at));
        assert_eq!(log.all()[..4], log_of(&expected));
        let others: Vec<u128> = log.all()[4..].iter().map(|(_, at)| *at).collect();
        let expected = [22_500, 26_500, 30_500].map(|at| u128::from(out) * at);
        assert_eq!(others, expected);
        nothing_left(&limits);
    }
}

/// One in doubt is due while a unit has its gate, and polls use the path.
/// That was the turn of those in doubt: a silent one is due next, and the
/// other one in doubt after it. The one that was kept waiting goes as soon as
/// it has its gate.
#[tokio::test(start_paused = true)]
async fn one_that_is_due_had_the_turn_of_its_kind() {
    let limits = Arc::new(RequestLimits::new(0));
    let log = Log::new();
    let polls = polls(&limits, &log);
    hub_ask(&limits, &log, (&there(1), SILENT), "lost", SECOND).await;
    holds(&limits, 11, 8 * SECOND).await;
    for (n, name, asks) in [
        (11, "kept", DOUBT),
        (12, "doubt", DOUBT),
        (13, "silent", SILENT),
    ] {
        hubs(&limits, &log, (n, asks), name, SECOND).await;
    }
    tokio::time::sleep(40 * SECOND).await;
    polls.abort();
    let _ = polls.await;
    let mut asks = log.names();
    asks.retain(|name| name != "live");
    assert_eq!(asks, ["lost", "silent", "kept", "doubt"]);
    nothing_left(&limits);
}

/// One whose wait is over and that nobody polls any more, or that is dropped
/// before it went, holds up no other: the next one's wait is over as long
/// after it as after one that went, and at once as it is dropped.
#[tokio::test(start_paused = true)]
async fn one_that_is_due_and_doesnt_go_holds_up_no_other() {
    for dropped in [false, true] {
        let limits = Arc::new(RequestLimits::new(0));
        let log = Log::new();
        hub_ask(&limits, &log, (&there(1), SILENT), "lost", SECOND).await;
        holds(&limits, 2, 5 * SECOND).await;
        let device = there(2);
        let mut first = Box::pin(limits.hub_turn(&device, SILENT));
        // It is due as of 4 s, and waits for the gate.
        assert!(
            tokio::time::timeout(ms(3_500), first.as_mut())
                .await
                .is_err()
        );
        hubs(&limits, &log, (3, SILENT), "second", SECOND).await;
        tokio::time::sleep(SECOND).await;
        assert_eq!(log.names(), ["lost"]);
        let second = match dropped {
            true => {
                drop(first);
                5_500
            }
            false => {
                tokio::time::sleep(20 * SECOND).await;
                drop(first);
                7_000
            }
        };
        tokio::time::sleep(5 * SECOND).await;
        assert_eq!(log.when("second"), [second], "{dropped}");
        nothing_left(&limits);
    }
}

/// Three are silent. The first is due, waits for its device and is dropped:
/// the others may go. The later one of them is polled before the other, as
/// on another thread, and leaves it the turn for as long as a task may take
/// to run.
#[tokio::test(start_paused = true)]
async fn the_order_stays_as_one_that_is_due_is_dropped() {
    let limits = Arc::new(RequestLimits::new(0));
    let log = Log::new();
    hub_ask(&limits, &log, (&there(1), SILENT), "lost", SECOND).await;
    holds(&limits, 2, 10 * SECOND).await;
    let devices = [2, 3, 4].map(there);
    let [mut first, mut second, mut third] =
        [0, 1, 2].map(|n| Box::pin(limits.hub_turn(&devices[n], SILENT)));
    for (asked, time) in [(&mut first, 3_500), (&mut second, 100), (&mut third, 100)] {
        let waits = tokio::time::timeout(ms(time), asked.as_mut()).await;
        assert!(waits.is_err());
    }
    drop(first);
    let early = tokio::time::timeout(ms(10), third.as_mut()).await;
    assert!(early.is_err(), "it went before the second");
    let turn = tokio::time::timeout(ms(10), second.as_mut()).await;
    drop(turn.expect("its turn has come").unwrap());
    drop((second, third));
    tokio::time::sleep(10 * SECOND).await;
    nothing_left(&limits);
}
