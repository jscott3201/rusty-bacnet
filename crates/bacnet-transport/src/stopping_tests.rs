use std::future::Future;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use tokio::sync::Notify;

use super::{StopGate, Tasks};

/// A stop that runs while another holds the gate waits for it, and only
/// one of them runs the stop.
#[tokio::test(start_paused = true)]
async fn a_second_stop_waits_for_the_first_and_runs_nothing() {
    let gate = Arc::new(StopGate::default());
    let runs = Arc::new(AtomicUsize::new(0));
    let release = Arc::new(Notify::new());
    let stop = |gate: Arc<StopGate>, runs: Arc<AtomicUsize>, release: Arc<Notify>| async move {
        if let Some(stopping) = gate.enter().await {
            runs.fetch_add(1, Ordering::SeqCst);
            release.notified().await;
            stopping.finish();
        }
    };
    let first = tokio::spawn(stop(gate.clone(), runs.clone(), release.clone()));
    tokio::time::sleep(Duration::from_millis(1)).await;
    let second = tokio::spawn(stop(gate.clone(), runs.clone(), release.clone()));
    tokio::time::sleep(Duration::from_millis(1)).await;
    assert!(!second.is_finished(), "the second stop waits for the first");
    release.notify_one();
    first.await.unwrap();
    second.await.unwrap();
    assert_eq!(runs.load(Ordering::SeqCst), 1);
    assert!(gate.is_stopped());
    assert!(
        gate.enter().await.is_none(),
        "a stop after one finished runs nothing"
    );
}

/// A cancelled stop opens the gate again: the stop waiting for it runs.
#[tokio::test(start_paused = true)]
async fn a_cancelled_stop_hands_the_stop_to_the_next() {
    let gate = Arc::new(StopGate::default());
    let first = {
        let gate = gate.clone();
        tokio::spawn(async move {
            let _stopping = gate.enter().await;
            std::future::pending::<()>().await;
        })
    };
    tokio::time::sleep(Duration::from_millis(1)).await;
    let second = {
        let gate = gate.clone();
        tokio::spawn(async move { gate.enter().await.map(super::Stopping::finish).is_some() })
    };
    tokio::time::sleep(Duration::from_millis(1)).await;
    assert!(!second.is_finished());
    first.abort();
    assert!(
        second.await.unwrap(),
        "the waiting stop takes the stop over"
    );
    assert!(gate.is_stopped());
}

/// A start opens the gate for the next stop.
#[tokio::test]
async fn open_lets_the_next_stop_run() {
    let gate = StopGate::default();
    gate.enter().await.unwrap().finish();
    assert!(gate.enter().await.is_none());
    gate.open();
    assert!(!gate.is_stopped());
    assert!(gate.enter().await.is_some());
}

/// A join cancelled part way keeps the task it waited for, and the next
/// stop joins it.
#[tokio::test(start_paused = true)]
async fn a_cancelled_join_leaves_its_task_for_the_next_stop() {
    let mut tasks = Tasks::default();
    // A task that ends only when its drop is noticed: abort ends it at its
    // next poll, which a paused runtime gives it here.
    tasks.push(tokio::spawn(std::future::pending()));
    let tasks = Arc::new(tasks);
    // Cancel the first stop before it can see the aborted task finish.
    {
        let stop = tasks.stop();
        tokio::pin!(stop);
        let polled = futures_poll_once(stop.as_mut()).await;
        assert!(polled.is_pending());
    }
    assert!(tasks.is_running(), "the cancelled join put its task back");
    tasks.stop().await;
    assert!(!tasks.is_running());
}

/// Poll `future` once.
async fn futures_poll_once<F: Future + Unpin>(mut future: F) -> std::task::Poll<F::Output> {
    std::future::poll_fn(|cx| std::task::Poll::Ready(std::pin::Pin::new(&mut future).poll(cx)))
        .await
}

/// An abort reads as stopped at once, and a stop after it still runs, to
/// join what the abort left (#2617); an abort after a stop changes nothing.
#[tokio::test]
async fn an_abort_reads_as_stopped_and_leaves_the_stop_to_run() {
    let gate = StopGate::default();
    gate.abort();
    assert!(gate.is_stopped());
    gate.abort();
    gate.enter()
        .await
        .expect("a stop runs after an abort")
        .finish();
    assert!(gate.is_stopped());
    gate.abort();
    assert!(gate.enter().await.is_none(), "still stopped");
    gate.open();
    assert!(!gate.is_stopped());
}

/// An abort that comes while a stop runs, which is then cancelled, is not
/// forgotten: the gate stays aborted, and the next stop runs (#2617).
#[tokio::test]
async fn an_abort_during_a_cancelled_stop_leaves_the_gate_aborted() {
    let gate = StopGate::default();
    let stopping = gate.enter().await.expect("the first stop runs");
    assert!(!gate.is_stopped());
    gate.abort();
    assert!(gate.is_stopped(), "an abort reads as stopped at once");
    drop(stopping);
    assert!(gate.is_stopped(), "the cancelled stop kept the abort");
    gate.enter().await.expect("the next stop runs").finish();
    assert!(gate.enter().await.is_none());
}

/// The link reads as closed on purpose from the moment its stop marks it
/// closed, or an abort comes, until a new start opens the gate (#3160);
/// entering the stop alone does not.
#[tokio::test]
async fn the_link_reads_as_closed_on_purpose_from_the_mark() {
    let gate = StopGate::default();
    assert!(!gate.closed_on_purpose());
    let stopping = gate.enter().await.expect("the stop runs");
    assert!(
        !gate.closed_on_purpose(),
        "not before the stop closes the link"
    );
    gate.mark_closed();
    assert!(gate.closed_on_purpose());
    stopping.finish();
    assert!(gate.closed_on_purpose());
    gate.open();
    assert!(!gate.closed_on_purpose());
    gate.abort();
    assert!(gate.closed_on_purpose(), "an abort marks it at once");
}

/// A stop cancelled after it closed the link still reads as closed on
/// purpose, though the gate is open for the next stop; one cancelled
/// before leaves the link running and the mark clear (#3160).
#[tokio::test]
async fn a_cancelled_stop_reads_as_closed_on_purpose_only_once_it_closed_the_link() {
    let gate = StopGate::default();
    drop(gate.enter().await.expect("the stop runs"));
    assert!(
        !gate.closed_on_purpose(),
        "cancelled before it closed the link"
    );
    let stopping = gate.enter().await.expect("the next stop runs");
    gate.mark_closed();
    drop(stopping);
    assert!(!gate.is_stopped(), "the gate is open for the next stop");
    assert!(
        gate.closed_on_purpose(),
        "cancelled after it closed the link"
    );
    gate.enter().await.expect("the next stop runs").finish();
    assert!(gate.closed_on_purpose());
    gate.open();
    assert!(!gate.closed_on_purpose(), "a start opens it again");
}

/// The link coming back by itself clears the mark until a stop's last mark
/// (#3173): a cancelled stop's mark goes, and so does one a running stop
/// made, or carried in from a cancelled one, before its last mark; the
/// last mark, a finished stop's and an abort's stay, so a link that comes
/// back between a stop's last mark and the end of its tasks still reads as
/// closed on purpose.
#[tokio::test]
async fn the_link_coming_back_clears_the_mark_until_the_last() {
    let gate = StopGate::default();
    let stopping = gate.enter().await.expect("the stop runs");
    gate.mark_closed();
    drop(stopping);
    gate.reopened();
    assert!(!gate.closed_on_purpose(), "the cancelled stop's mark goes");
    assert!(!gate.is_stopped());

    let stopping = gate.enter().await.expect("the next stop runs");
    gate.mark_closed();
    gate.reopened();
    assert!(
        !gate.closed_on_purpose(),
        "a running stop's first mark goes"
    );
    gate.mark_closed();
    gate.mark_last();
    gate.reopened();
    assert!(gate.closed_on_purpose(), "the last mark stays");
    stopping.finish();
    gate.reopened();
    assert!(gate.closed_on_purpose(), "a finished stop keeps its mark");

    // A mark a cancelled stop left, carried into the next stop, goes too,
    // so that stop cancelled before it marks leaves the link running.
    let carried = StopGate::default();
    let stopping = carried.enter().await.expect("the stop runs");
    carried.mark_closed();
    drop(stopping);
    let stopping = carried.enter().await.expect("the next stop runs");
    assert!(carried.closed_on_purpose(), "carried into the next stop");
    carried.reopened();
    drop(stopping);
    assert!(!carried.closed_on_purpose(), "the link runs again");

    let aborted = StopGate::default();
    let stopping = aborted.enter().await.expect("the stop runs");
    aborted.abort();
    aborted.reopened();
    assert!(aborted.closed_on_purpose(), "an abort during a stop stays");
    drop(stopping);
    aborted.reopened();
    assert!(aborted.closed_on_purpose(), "an abort stays");
}

/// The record of a link closed on purpose costs the gate no room (#3160):
/// every transport holds one, and a node holds its transport by value until
/// it starts, so a larger gate grows the futures that hold a node.
#[test]
fn the_gate_is_no_larger_than_before_the_record() {
    #[allow(dead_code)]
    enum Before {
        Open,
        Aborted,
        Stopping {
            running: tokio::sync::watch::Receiver<bool>,
            aborted: bool,
        },
        Stopped,
    }
    assert_eq!(
        std::mem::size_of::<StopGate>(),
        std::mem::size_of::<std::sync::Mutex<Before>>()
    );
}
