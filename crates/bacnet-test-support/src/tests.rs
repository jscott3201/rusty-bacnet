use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use tokio::net::{TcpListener, TcpStream};
use tokio::time::Instant;

use super::*;

/// The panic message of `task`, which must panic.
async fn panic_of(task: tokio::task::JoinHandle<()>) -> String {
    let payload = task.await.expect_err("the wait panics").into_panic();
    match payload.downcast::<String>() {
        Ok(message) => *message,
        Err(payload) => (*payload.downcast::<&str>().unwrap()).to_owned(),
    }
}

/// `file:line` of the line before the one that calls this.
#[track_caller]
fn line_above() -> String {
    let here = Location::caller();
    format!("{}:{}:", here.file(), here.line() - 1)
}

#[tokio::test(start_paused = true)]
async fn bounded_returns_the_output_of_a_step_that_finishes() {
    assert_eq!(bounded(async { 7 }).await, 7);
    let (tx, rx) = tokio::sync::oneshot::channel();
    tx.send(3).unwrap();
    assert_eq!(bounded(rx).await, Ok(3), "an IntoFuture, by value");
}

#[tokio::test(start_paused = true)]
async fn bounded_fails_a_stuck_step_at_the_deadline_naming_the_caller() {
    let start = Instant::now();
    let task = tokio::spawn(bounded(std::future::pending::<()>()));
    let at = line_above();
    let message = panic_of(task).await;
    assert!(message.starts_with(&at), "{message}");
    assert!(message.contains("did not finish within 10s"), "{message}");
    assert_eq!(
        start.elapsed(),
        DEADLINE,
        "on the paused clock, no real time"
    );
}

#[tokio::test(start_paused = true)]
async fn bounded_for_keeps_the_deadline_it_is_given() {
    let start = Instant::now();
    let task = tokio::spawn(bounded_for(
        Duration::from_secs(60),
        tokio::time::sleep(Duration::from_secs(30)),
    ));
    task.await.unwrap();
    assert_eq!(start.elapsed(), Duration::from_secs(30));
    let task = tokio::spawn(bounded_for(
        Duration::from_secs(60),
        std::future::pending::<()>(),
    ));
    let message = panic_of(task).await;
    assert!(message.contains("within 60s"), "{message}");
    assert_eq!(start.elapsed(), Duration::from_secs(90));
}

#[tokio::test(start_paused = true)]
async fn wait_until_moves_a_paused_clock_on_to_a_timed_condition() {
    let start = Instant::now();
    wait_until("three seconds to pass", async || {
        start.elapsed() >= Duration::from_secs(3)
    })
    .await;
    let waited = start.elapsed();
    assert!(
        (Duration::from_secs(3)..Duration::from_millis(3_010)).contains(&waited),
        "one step past the condition at most: {waited:?}"
    );
}

#[tokio::test(start_paused = true)]
async fn wait_until_fails_naming_the_caller_and_what_it_waited_for() {
    let start = Instant::now();
    let task = tokio::spawn(wait_until("a flag nothing sets", async || false));
    let at = line_above();
    let message = panic_of(task).await;
    assert!(message.starts_with(&at), "{message}");
    assert!(message.contains("for a flag nothing sets"), "{message}");
    assert_eq!(start.elapsed(), DEADLINE);
}

#[tokio::test(start_paused = true)]
async fn wait_until_for_keeps_the_deadline_it_is_given() {
    let deadline = Duration::from_secs(1);
    let start = Instant::now();
    let task = tokio::spawn(wait_until_for(
        deadline,
        "a flag nothing sets",
        async || false,
    ));
    let at = line_above();
    let message = panic_of(task).await;
    assert!(message.starts_with(&at), "{message}");
    assert!(
        message.contains("after 1s, for a flag nothing sets"),
        "{message}"
    );
    assert_eq!(start.elapsed(), deadline);
}

#[tokio::test(start_paused = true)]
async fn wait_until_awaits_a_predicate_that_takes_a_lock() {
    let value = Arc::new(tokio::sync::Mutex::new(0));
    let writer = Arc::clone(&value);
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(5)).await;
        *writer.lock().await = 2;
    });
    wait_until("the value to be written", async || *value.lock().await == 2).await;
}

#[tokio::test(start_paused = true)]
async fn spin_until_lets_other_tasks_run_and_holds_a_paused_clock() {
    let flag = Arc::new(AtomicBool::new(false));
    let setter = Arc::clone(&flag);
    tokio::spawn(async move {
        for _ in 0..100 {
            tokio::task::yield_now().await;
        }
        setter.store(true, Ordering::SeqCst);
    });
    let start = Instant::now();
    spin_until("the task to set the flag", async || {
        flag.load(Ordering::SeqCst)
    })
    .await;
    assert_eq!(start.elapsed(), Duration::ZERO, "the clock stayed still");
}

#[tokio::test(start_paused = true)]
async fn spin_until_fails_on_the_wall_clock_naming_what_it_waited_for() {
    let deadline = Duration::from_millis(200);
    let start = Instant::now();
    let wall = std::time::Instant::now();
    let task = tokio::spawn(spin_until_for(
        deadline,
        "a flag nothing sets",
        async || false,
    ));
    let message = panic_of(task).await;
    assert!(message.contains("for a flag nothing sets"), "{message}");
    assert!(message.contains("of the wall clock"), "{message}");
    assert!(wall.elapsed() >= deadline, "not before its deadline");
    assert_eq!(start.elapsed(), Duration::ZERO, "the clock stayed still");
}

#[tokio::test(start_paused = true)]
async fn spin_until_checks_its_rounds_however_short_the_deadline() {
    let checks = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&checks);
    let task = tokio::spawn(spin_until_for(
        Duration::ZERO,
        "a flag nothing sets",
        async move || {
            counted.fetch_add(1, Ordering::SeqCst);
            false
        },
    ));
    panic_of(task).await;
    assert!(
        checks.load(Ordering::SeqCst) >= ROUNDS,
        "a stalled runner can't fail a wait before it has had its polls"
    );
}

#[tokio::test(start_paused = true)]
async fn poll_io_finishes_real_io_without_moving_a_paused_clock() {
    let listener = poll_io(TcpListener::bind("127.0.0.1:0")).await.unwrap();
    let address = listener.local_addr().unwrap();
    let start = Instant::now();
    let (accepted, connected) =
        poll_io(async { tokio::join!(listener.accept(), TcpStream::connect(address)) }).await;
    accepted.unwrap();
    connected.unwrap();
    assert_eq!(start.elapsed(), Duration::ZERO, "the clock stayed still");
}
