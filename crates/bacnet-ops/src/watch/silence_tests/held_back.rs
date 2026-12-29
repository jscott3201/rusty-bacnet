//! Requests of the hub's that are held back from the ones kept together
//! (#3231): nothing of them was sent, so none says anything of the device or
//! of an object, whichever kind of ask it was. The hub's own tasks are in no
//! unit, so these tests run the device's scheduler themselves, in one whose
//! longest time is over.

use std::cell::Cell;
use std::future::Future;
use std::pin::{Pin, pin};
use std::sync::Arc;
use std::time::Duration;

use tokio::task::JoinHandle;
use tokio::time::Instant;

use super::super::device;
use super::super::hub::{Lease, Phase, WatchOptions, abort_and_join};
use super::super::test_lab::{RP, RPM, ai, lab_at};
use super::{Case, EVERY, REQUESTS, TICK, is_live, is_unreachable, polling, unanswered};

const MINUTE: Duration = Duration::from_secs(60);

/// Leases on AI 1 to `inputs`, the scheduler of their device, which runs
/// only while the test polls it, and the hub's other tasks, for its end.
fn watch(
    case: &Case,
    inputs: u32,
) -> (
    Vec<Lease>,
    impl Future<Output = ()> + use<>,
    Vec<JoinHandle<()>>,
) {
    let leases = case.watch(inputs);
    let inner = Arc::clone(&case.lab.hub.inner);
    // The last task is the hub's own run of it, never polled so far. The
    // others go on: they take in what the device sends unasked.
    let mut tasks = inner.tasks.lock().unwrap().close();
    tasks.pop().expect("the hub started one").abort();
    let slot = inner.registry.table().devices.get(&case.lab.at).cloned();
    let slot = slot.expect("the hub made one");
    (leases, device::run(inner, lab_at(), slot), tasks)
}

/// Run `scheduler` for `time`, looking at the points now and then.
async fn go(mut scheduler: Pin<&mut impl Future<Output = ()>>, time: Duration, look: impl Fn()) {
    let until = Instant::now() + time;
    while Instant::now() < until {
        let ended = tokio::time::timeout(2 * TICK, scheduler.as_mut()).await;
        assert!(ended.is_err(), "it has points left");
        look();
    }
}

/// Run `scheduler` for `time` with each of its requests held back, once the
/// one that is out has ended.
async fn held_back(
    case: &Case,
    mut scheduler: Pin<&mut impl Future<Output = ()>>,
    time: Duration,
    look: impl Fn(),
) {
    let limits = case.lab.client.limits();
    let (device, longest) = (lab_at(), Duration::from_millis(100));
    let work = async {
        // The unit's time runs from its first turn.
        tokio::select! {
            turn = limits.turn(&device) => drop(turn),
            () = scheduler.as_mut() => panic!("it has points left"),
        }
        go(scheduler.as_mut(), MINUTE, || {}).await;
        let (sent, turns) = (
            case.lab.services().len(),
            &case.lab.hub.inner.registry.turns,
        );
        let (from, before) = (Instant::now(), turns.so_far());
        turns.stop_after(before + 100 + 10 * (time.as_millis() / TICK.as_millis()) as usize);
        go(scheduler, time, look).await;
        assert_eq!(case.lab.services().len(), sent, "nothing went out");
        // A tick, a job's start and its end: no job goes at every turn.
        let ticks = (from.elapsed().as_millis() / TICK.as_millis()) as usize;
        let woke = turns.so_far() - before;
        assert!(woke <= 3 * ticks, "{woke} turns in {ticks} ticks");
        turns.stop_after(0);
    };
    limits.together(&device, longest, work).await;
}

/// A device that needs two attempts, one of whose objects never answers and
/// which leaves the question which instance it is unanswered. For two hours
/// every poll, start, ask of the silent object and ask of the question is
/// held back: no point is unreachable that wasn't, no size is learnt, and at
/// the end the polls go on at once, with no probe before them.
#[tokio::test(start_paused = true)]
async fn no_ask_held_back_counts_as_a_silence() {
    let case = Case::start(4, polling(), REQUESTS[2]).await;
    case.lab.strange().await;
    case.lab.silent(|silent| silent.wildcard = true);
    let (leases, scheduler, tasks) = watch(&case, 3);
    let mut scheduler = pin!(scheduler);
    // Its polls show that it needs two before the object is silent.
    go(scheduler.as_mut(), MINUTE, || {}).await;
    case.lab.quirks.late.lock().unwrap().all = case.one * 3 / 2;
    go(scheduler.as_mut(), MINUTE, || {}).await;
    case.lab.silent(|silent| silent.objects = vec![ai(2)]);
    go(scheduler.as_mut(), 5 * MINUTE, || {}).await;
    let healthy = [&leases[0], &leases[2]];
    assert!(healthy.into_iter().all(is_live) && unanswered(&leases[1]));

    let mut late = Vec::new();
    held_back(&case, scheduler.as_mut(), MINUTE, || {}).await;
    // One that comes meanwhile is started in vain.
    late.extend(case.watch(4).pop());
    held_back(&case, scheduler.as_mut(), 120 * MINUTE, || {
        assert!(unanswered(&leases[1]), "{:?}", leases[1].snapshot());
        for lease in healthy.into_iter().chain(&late) {
            assert!(!is_unreachable(lease), "{:?}", lease.snapshot());
        }
    })
    .await;
    assert_eq!(late[0].snapshot().state, Phase::Failed);
    assert_eq!(case.lab.client.rpm_limit(&case.lab.at), None);

    let from = Instant::now();
    go(scheduler.as_mut(), EVERY + 2 * case.one, || {}).await;
    assert!(healthy.into_iter().chain(&late).all(is_live));
    let polled = case.lab.sent_at(RPM).into_iter().find(|at| *at >= from);
    let asked = case.lab.sent_at(RP).into_iter().find(|at| *at >= from);
    assert!(
        asked.is_none_or(|asked| polled < Some(asked)),
        "a poll first"
    );

    // The device goes: its probe has the two attempts its answers needed.
    case.lab
        .silent(|silent| silent.then = vec![true; 1_000].into());
    let from = Instant::now();
    while !leases.iter().all(is_unreachable) {
        assert!(from.elapsed() <= EVERY + case.budget + 3 * case.one);
        go(scheduler.as_mut(), TICK, || {}).await;
    }
    let probes = case.lab.sent_at(RP).into_iter().filter(|at| *at >= from);
    assert_eq!(probes.count(), 2);

    drop((leases, late));
    case.lab.silent(|silent| silent.then.clear());
    scheduler.await;
    abort_and_join(tasks).await;
    case.lab.stop().await;
}

/// A silent device whose probes are held back for ten minutes, and the
/// questions an announcement at its address cues too: it stays silent, as
/// nothing was heard of it, and the first probe that goes finds it.
#[tokio::test(start_paused = true)]
async fn a_probe_held_back_leaves_a_silent_device_as_it_is() {
    let options = WatchOptions {
        poll_every: MINUTE,
        ..polling()
    };
    let case = Case::start(2, options, REQUESTS[1]).await;
    let (leases, scheduler, tasks) = watch(&case, 2);
    let mut scheduler = pin!(scheduler);
    go(scheduler.as_mut(), MINUTE / 2, || {}).await;
    case.lab
        .silent(|silent| silent.then = vec![true; 1_000].into());
    go(scheduler.as_mut(), 5 * MINUTE, || {}).await;
    assert!(leases.iter().all(is_unreachable));
    case.lab.silent(|silent| silent.then.clear());
    let look = || {
        for lease in &leases {
            assert!(is_unreachable(lease), "{:?}", lease.snapshot());
        }
    };
    held_back(&case, scheduler.as_mut(), 5 * MINUTE, look).await;
    let announced = Cell::new(false);
    held_back(&case, scheduler.as_mut(), 5 * MINUTE, || {
        look();
        if !announced.replace(true) {
            case.lab.announce(4242);
        }
    })
    .await;
    // One wait of the backoff's, the poll and the starts after it.
    go(scheduler.as_mut(), MINUTE + 2 * TICK, || {}).await;
    assert!(leases.iter().all(is_live));
    drop(leases);
    scheduler.await;
    abort_and_join(tasks).await;
    case.lab.stop().await;
}
