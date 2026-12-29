//! A managed subscription's renewal turns (#1791, #3241), on a paused clock:
//! renewals wait for theirs and hold it until their answer, the first request
//! goes without one, and one that comes too late sends nothing.

use super::schedule_tests::{Bench, LIFETIME, options};
use super::*;
use std::num::NonZeroU8;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

/// One renewal at a time, and in so many turns if it isn't answered.
#[derive(Debug)]
struct Gate {
    permit: Arc<Semaphore>,
    /// What each turn was asked for with.
    asked: StdMutex<Vec<DueRenewal>>,
    turns: u8,
    attempts: Option<NonZeroU8>,
}

impl Gate {
    fn new(turns: u8, attempts: Option<NonZeroU8>) -> Arc<Self> {
        Arc::new(Self {
            permit: Arc::new(Semaphore::new(1)),
            asked: StdMutex::default(),
            turns,
            attempts,
        })
    }

    fn is_free(&self) -> bool {
        self.permit.available_permits() == 1
    }
}

struct Held {
    _permit: OwnedSemaphorePermit,
    gate: Arc<Semaphore>,
    left: u8,
    attempts: Option<NonZeroU8>,
}

fn wait(gate: Arc<Semaphore>, left: u8, attempts: Option<NonZeroU8>) -> RenewalWait {
    Box::pin(async move {
        Box::new(Held {
            _permit: Arc::clone(&gate).acquire_owned().await.unwrap(),
            gate,
            left,
            attempts,
        }) as Box<dyn RenewalTurn>
    })
}

impl RenewalTurns for Gate {
    fn turn(&self, renewal: DueRenewal) -> RenewalWait {
        self.asked.locked().push(renewal);
        wait(Arc::clone(&self.permit), self.turns - 1, self.attempts)
    }
}

impl RenewalTurn for Held {
    fn attempts(&self) -> Option<NonZeroU8> {
        self.attempts
    }

    fn ended(self: Box<Self>, result: Result<(), &Error>) -> Option<RenewalWait> {
        let again = result.is_err() && self.left > 0;
        again.then(|| wait(Arc::clone(&self.gate), self.left - 1, self.attempts))
    }
}

/// The options of these tests with the turns of `gate`.
fn gated(gate: &Arc<Gate>) -> ManagedCovSubscriptionOptions {
    options().with_renewal_turns(Arc::clone(gate) as Arc<dyn RenewalTurns>)
}

const SECOND: Duration = Duration::from_secs(1);
/// From an answer until the next renewal is due, and until it is too late.
const DUE: Duration = Duration::from_secs(240);
const MARGIN: Duration = Duration::from_secs(60);

#[tokio::test(start_paused = true)]
async fn renewals_wait_for_and_hold_their_turns() {
    let mut bench = Bench::new().await;
    let gate = Gate::new(1, None);
    // The caller has the turn for the first request, which goes anyway.
    let held = Arc::clone(&gate.permit).acquire_owned().await.unwrap();
    let managed = bench.managed(gated(&gate)).await;
    let answered = tokio::time::Instant::now();
    let mut events = managed.events();

    // The renewal is due, and waits while another has the turn.
    tokio::time::sleep(DUE + MARGIN / 2).await;
    assert!(bench.is_idle());
    let due = DueRenewal {
        attempts: NonZeroU8::new(4).unwrap(),
        ..DueRenewal::new(answered + DUE, MARGIN)
    };
    assert_eq!(*gate.asked.locked(), [due]);
    drop(held);
    let renewal = bench.request().await;
    assert_eq!(bench.since(), DUE + MARGIN / 2);
    assert!(!gate.is_free(), "the renewal has it");
    bench.answer(renewal).await;
    assert!(matches!(
        events.recv().await.unwrap(),
        ManagedCovSubscriptionEvent::Renewed { .. }
    ));
    assert!(gate.is_free(), "and lets go at its answer");

    // A stop while the next renewal waits for its turn ends it at once and
    // sends nothing; one while a renewal is out frees the turn.
    let held = Arc::clone(&gate.permit).acquire_owned().await.unwrap();
    tokio::time::sleep(DUE + SECOND).await;
    let before = tokio::time::Instant::now();
    managed.stop().await;
    assert_eq!(before.elapsed(), Duration::ZERO);
    drop(held);
    assert!(gate.is_free() && bench.is_idle());
    let managed = bench.managed(gated(&gate)).await;
    bench.request().await;
    assert!(!gate.is_free());
    managed.stop().await;
    assert!(gate.is_free());
    bench.close().await;
}

/// No renewal begins any more: one that waits gives its turn up, and with none
/// due the task ends too. One that is out has its answer before, and none
/// follows it.
#[tokio::test(start_paused = true)]
async fn no_renewal_begins_once_they_are_to_stop() {
    let mut bench = Bench::new().await;
    let gate = Gate::new(1, None);
    let is_over = async |managed: &ManagedCovSubscription| {
        tokio::time::sleep(SECOND / 100).await;
        managed.is_finished()
    };
    let held = Arc::clone(&gate.permit).acquire_owned().await.unwrap();
    for due in [false, true] {
        let managed = bench.managed(gated(&gate)).await;
        let mut events = managed.events();
        tokio::time::sleep(if due { DUE + SECOND } else { SECOND }).await;
        managed.stop_renewing();
        assert!(is_over(&managed).await, "{due}");
        assert!(events.try_recv().is_err(), "nothing failed");
    }
    drop(held);
    assert!(gate.is_free() && bench.is_idle());

    let managed = bench.managed(gated(&gate)).await;
    let mut events = managed.events();
    let renewal = bench.request().await;
    managed.stop_renewing();
    assert!(!is_over(&managed).await && !gate.is_free());
    bench.answer(renewal).await;
    assert!(is_over(&managed).await && gate.is_free());
    let event = events.try_recv().unwrap();
    assert!(matches!(event, ManagedCovSubscriptionEvent::Renewed { .. }));
    bench.close().await;
}

/// A first renewal with a time of its own is due then, by the same margin, and
/// ends with the lifetime all the same.
#[tokio::test(start_paused = true)]
async fn an_early_first_renewal_ends_with_its_lifetime() {
    let mut bench = Bench::new().await;
    let gate = Gate::new(1, None);
    let options = gated(&gate).with_first_renewal_after(10 * SECOND);
    let managed = bench.managed(options).await;
    let answered = tokio::time::Instant::now();
    bench.request().await;
    let asked = gate.asked.locked().pop().unwrap();
    assert_eq!(asked.due - answered, 10 * SECOND);
    assert_eq!(asked.ends - answered, DUE + MARGIN);
    assert_eq!(asked.margin, MARGIN);
    managed.stop().await;
    bench.close().await;
}

/// A renewal whose turn doesn't come within its lifetime isn't sent. It fails
/// as one that the client's own side held back, which says nothing of the
/// device; also if its turn comes in that very instant.
#[tokio::test(start_paused = true)]
async fn one_that_comes_too_late_sends_nothing() {
    for just_then in [false, true] {
        let mut bench = Bench::new().await;
        let gate = Gate::new(1, None);
        let held = Arc::clone(&gate.permit).acquire_owned().await.unwrap();
        if just_then {
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_secs(u64::from(LIFETIME))).await;
                drop(held);
            });
        } else {
            std::mem::forget(held);
        }
        let managed = bench.managed(gated(&gate)).await;
        let mut events = managed.events();
        let event = events.recv().await.unwrap();
        assert!(matches!(
            event,
            ManagedCovSubscriptionEvent::RenewalFailed { .. }
        ));
        let lifetime = Duration::from_secs(u64::from(LIFETIME));
        assert_eq!(bench.since(), lifetime, "{just_then}");
        let error = managed.renewal_error().unwrap();
        assert!(matches!(error, Error::LimitReached(_)), "{error}");
        tokio::time::sleep(SECOND).await;
        assert!(bench.is_idle() && managed.is_finished());
        assert_eq!(gate.is_free(), just_then, "the turn that came is free");
    }
}

/// A notification that names less time than is known to be left moves the end
/// that a waiting renewal has to come before. One that names more doesn't, nor
/// does a zero, which a device may send for a subscription without an end.
#[tokio::test(start_paused = true)]
async fn a_notification_moves_the_end_of_one_that_waits() {
    for (left, ends) in [(20, 30), (55, 60), (0, 60)] {
        let mut bench = Bench::new().await;
        let gate = Gate::new(1, None);
        let _held = Arc::clone(&gate.permit).acquire_owned().await.unwrap();
        let managed = bench.managed(gated(&gate)).await;
        let mut events = managed.events();
        tokio::time::sleep(DUE + 10 * SECOND).await;
        bench.notify(left).await;
        while !matches!(
            events.recv().await.unwrap(),
            ManagedCovSubscriptionEvent::RenewalFailed { .. }
        ) {}
        assert_eq!(bench.since(), DUE + ends * SECOND, "{left}");
        assert!(bench.is_idle());
    }
}

/// As the client's receive side ends no renewal waits on for its turn.
#[tokio::test(start_paused = true)]
async fn one_that_waits_ends_with_the_receive_side() {
    let mut bench = Bench::new().await;
    let gate = Gate::new(1, None);
    let _held = Arc::clone(&gate.permit).acquire_owned().await.unwrap();
    let managed = bench.managed(gated(&gate)).await;
    let mut events = managed.events();
    tokio::time::sleep(DUE + SECOND).await;
    let _client = bench.unplugged();
    let event = timeout(SECOND, events.recv()).await.unwrap().unwrap();
    assert!(matches!(
        event,
        ManagedCovSubscriptionEvent::ReceiveEnded { .. }
    ));
}

/// A turn may let a renewal be sent less often than the client's settings do,
/// and give it another one after that. If the last doesn't come in time, the
/// failure is that of the attempt before: the device was silent.
#[tokio::test(start_paused = true)]
async fn an_unanswered_one_goes_again_in_another_turn() {
    let once = NonZeroU8::new(1);
    for in_time in [true, false] {
        let mut bench = Bench::new().await;
        let gate = Gate::new(3, once);
        let managed = bench.managed(gated(&gate)).await;
        let mut events = managed.events();
        bench.request().await;
        assert_eq!(bench.since(), DUE);
        // Another is in line, and gets the turn after the first attempt.
        let next = Arc::clone(&gate.permit).acquire_owned();
        let other = tokio::spawn(async move {
            let held = next.await.unwrap();
            tokio::time::sleep(if in_time { 5 * SECOND } else { MARGIN }).await;
            drop(held);
        });
        tokio::task::yield_now().await;
        if in_time {
            let again = bench.request().await;
            assert_eq!(bench.since(), DUE + 6 * SECOND, "the timeout and the other");
            bench.answer(again).await;
            let event = events.recv().await.unwrap();
            assert!(matches!(event, ManagedCovSubscriptionEvent::Renewed { .. }));
        } else {
            let event = events.recv().await.unwrap();
            assert!(matches!(
                event,
                ManagedCovSubscriptionEvent::RenewalFailed { .. }
            ));
            assert_eq!(bench.since(), DUE + MARGIN);
            let error = managed.renewal_error().unwrap();
            assert!(!matches!(error, Error::LimitReached(_)), "{error}");
        }
        other.await.unwrap();
        assert_eq!(gate.asked.locked().len(), 1);
        assert!(gate.is_free());
    }
}
