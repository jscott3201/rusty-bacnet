//! The leases a mass cancel hands back (#3024): the waiters end at once,
//! the invoke IDs stay leased until the hold is let go of, a timed hold
//! always ends, and letting go touches only the leases it held.

use std::time::Duration;

use bacnet_endpoint_core::coordinator::{CanonicalPeer, LeaseMetadata, ReserveError};
use bacnet_endpoint_core::host::LeaseHolds as _;
use bacnet_types::enums::ConfirmedServiceChoice;
use tokio::sync::oneshot::error::TryRecvError;

use super::super::coordinated::CoordinatedRegistrationError;
use super::super::test_support::{coordinated_tsm, register};
use super::super::{Tsm, TsmConfig};

const PEER: &[u8] = &[7];
const HOLD: Duration = Duration::from_secs(6);

fn read(tsm: &mut Tsm) -> (u8, super::super::TransactionRegistration) {
    register(
        tsm,
        PEER,
        CanonicalPeer::direct(PEER),
        ConfirmedServiceChoice::READ_PROPERTY,
        false,
    )
}

/// Another role's lease to the same device, straight from the pool.
fn lease(
    coordinator: &bacnet_endpoint_core::coordinator::OutboundTransactionCoordinator,
) -> Result<u8, ReserveError> {
    coordinator
        .reserve(LeaseMetadata::notification(
            CanonicalPeer::direct(PEER),
            ConfirmedServiceChoice::CONFIRMED_COV_NOTIFICATION,
        ))
        .map(|token| token.invoke_id())
}

/// Each of the three mass cancels ends the waiters at once and keeps the
/// invoke IDs leased; dropping what it returned gives them back.
#[test]
fn a_mass_cancel_ends_the_waiters_and_keeps_their_invoke_ids_leased() {
    type Cancel = fn(&mut Tsm) -> super::HeldLeases;
    let cancels: [Cancel; 3] = [
        Tsm::cancel_all_transactions,
        Tsm::stop_client,
        Tsm::close_coordinated,
    ];
    for cancel in cancels {
        let (mut tsm, coordinator) = coordinated_tsm();
        let (_, mut first) = read(&mut tsm);
        let (_, mut second) = read(&mut tsm);

        let held = cancel(&mut tsm);
        assert_eq!(held.len(), 2);
        assert_eq!(tsm.pending_count(), 0);
        for waiter in [&mut first, &mut second] {
            assert!(
                matches!(waiter.response.try_recv(), Err(TryRecvError::Closed)),
                "the waiter has ended"
            );
        }
        assert_eq!(coordinator.active_count().unwrap(), 2, "still leased");

        drop(held);
        assert_eq!(coordinator.active_count().unwrap(), 0);
    }
}

/// While the hold lasts no role gets a held invoke ID, however many it
/// leases: with the rest of the pool taken, the next lease is refused, not
/// given the held one.
#[test]
fn no_role_is_leased_a_held_invoke_id() {
    let (mut tsm, coordinator) = coordinated_tsm();
    let (held_id, _registration) = read(&mut tsm);
    let held = tsm.stop_client();

    let others: Vec<u8> = (0..255).map(|_| lease(&coordinator).unwrap()).collect();
    assert!(!others.contains(&held_id));
    assert_eq!(lease(&coordinator), Err(ReserveError::Exhausted));

    drop(held);
    assert_eq!(lease(&coordinator), Ok(held_id));
}

/// Nothing to hold is nothing held: no lease, or a TSM whose seat closed
/// before.
#[test]
fn a_cancel_with_nothing_open_holds_nothing() {
    let (mut tsm, coordinator) = coordinated_tsm();
    assert_eq!(tsm.stop_client().len(), 0);
    assert_eq!(tsm.close_coordinated().len(), 0);
    assert_eq!(tsm.cancel_all_transactions().len(), 0);
    assert_eq!(coordinator.active_count().unwrap(), 0);
    assert_eq!(
        tsm.register_coordinated_transaction_with_progress(
            PEER.into(),
            CanonicalPeer::direct(PEER),
            ConfirmedServiceChoice::READ_PROPERTY,
            false,
        )
        .err(),
        Some(CoordinatedRegistrationError::CoordinatorUnavailable)
    );
}

/// Letting go gives back the exact leases held: an invoke ID that ended
/// another way meanwhile and was leased again stays with its new holder.
#[test]
fn letting_go_leaves_a_later_lease_of_the_same_invoke_id_alone() {
    let (mut tsm, coordinator) = coordinated_tsm();
    let (invoke_id, _registration) = read(&mut tsm);
    let token = tsm.coordinated_token(PEER, invoke_id).unwrap();
    let held = tsm.stop_client();

    // The node's dispatch ends the lease on its answer; another role then
    // takes every ID, this one included.
    coordinator.release(token).unwrap();
    let taken: Vec<u8> = (0..256).map(|_| lease(&coordinator).unwrap()).collect();
    assert!(taken.contains(&invoke_id));

    drop(held);
    assert_eq!(coordinator.active_count().unwrap(), 256);
}

/// The timed hold: leased until the hold has passed, to the tick, and
/// free from then on.
#[tokio::test(start_paused = true)]
async fn a_timed_hold_ends_when_its_time_has_passed() {
    let (mut tsm, coordinator) = coordinated_tsm();
    let (_, request) = read(&mut tsm);
    drop(request);
    tsm.stop_client().release_after(HOLD);

    tokio::time::sleep(HOLD - Duration::from_millis(1)).await;
    assert_eq!(coordinator.active_count().unwrap(), 1, "held to the end");
    tokio::time::sleep(Duration::from_millis(1)).await;
    tokio::task::yield_now().await;
    assert_eq!(coordinator.active_count().unwrap(), 0);
}

/// The hold's time runs from the request's end, not from the stop: while
/// anything of the request still holds the transaction's owner, as a send
/// in progress does, the lease stays, however long that is. Each part of
/// the request keeps it alone.
#[tokio::test(start_paused = true)]
async fn a_timed_hold_starts_only_when_the_request_has_ended() {
    let (mut tsm, coordinator) = coordinated_tsm();
    let (_, request) = read(&mut tsm);
    let super::super::TransactionRegistration {
        owner,
        response,
        progress,
    } = request;
    tsm.stop_client().release_after(HOLD);

    tokio::time::sleep(HOLD * 10).await;
    assert_eq!(coordinator.active_count().unwrap(), 1, "the request lives");
    drop((response, progress));
    tokio::time::sleep(HOLD * 10).await;
    assert_eq!(coordinator.active_count().unwrap(), 1, "a send borrows it");
    // What a send reads through the owner is still there.
    assert!(owner.data_attributes().is_empty());

    drop(owner);
    tokio::time::sleep(HOLD - Duration::from_millis(1)).await;
    assert_eq!(coordinator.active_count().unwrap(), 1, "held to the end");
    tokio::time::sleep(Duration::from_millis(1)).await;
    tokio::task::yield_now().await;
    assert_eq!(coordinator.active_count().unwrap(), 0);
}

/// A hold's timer that is already waiting ends when the node's link
/// stops: the task itself, not only the lease, and no time passes.
#[tokio::test(start_paused = true)]
async fn a_waiting_timer_ends_with_the_nodes_link() {
    let alive = || {
        tokio::runtime::Handle::current()
            .metrics()
            .num_alive_tasks()
    };
    let (mut tsm, coordinator) = coordinated_tsm();
    let (_, request) = read(&mut tsm);
    let before = alive();
    tsm.stop_client().release_after(HOLD);
    assert_eq!(alive(), before, "no timer while the request lives");
    drop(request);
    tokio::task::yield_now().await;
    assert_eq!(alive(), before + 1, "the timer waits");
    assert_eq!(coordinator.active_count().unwrap(), 1);

    let asked = tokio::time::Instant::now();
    coordinator.link_stopped();
    assert_eq!(coordinator.active_count().unwrap(), 0);
    tokio::task::yield_now().await;
    assert_eq!(alive(), before, "the timer's task has ended");
    assert_eq!(tokio::time::Instant::now(), asked);
}

/// A runtime that shuts down before the hold has passed drops the timer,
/// and the leases go back with it; a request that ends after its runtime
/// has gone gives its lease back there and then.
#[test]
fn a_timed_hold_ends_with_its_runtime() {
    let (mut tsm, coordinator) = coordinated_tsm();
    let (_, ended) = read(&mut tsm);
    let (_, open) = read(&mut tsm);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    runtime.block_on(async {
        tsm.stop_client().release_after(HOLD);
        drop(ended);
    });
    assert_eq!(coordinator.active_count().unwrap(), 2);
    drop(runtime);
    assert_eq!(coordinator.active_count().unwrap(), 1, "the timer went");
    drop(open);
    assert_eq!(coordinator.active_count().unwrap(), 0);
}

/// A hold begun while the runtime is already shutting down, from the drop
/// of a task it aborts as a closing seat's is, ends there too: the timer
/// it would have run on is dropped as it is made.
#[test]
fn a_timed_hold_begun_in_a_runtimes_shutdown_ends_at_once() {
    struct Closing(Option<super::HeldLeases>);
    impl Drop for Closing {
        fn drop(&mut self) {
            if let Some(held) = self.0.take() {
                held.release_after(HOLD);
            }
        }
    }

    let (mut tsm, coordinator) = coordinated_tsm();
    let (_, request) = read(&mut tsm);
    let closing = Closing(Some(tsm.close_coordinated()));
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    // The request's own task goes in the same shutdown, after the seat's.
    runtime.spawn(async move {
        let _closing = closing;
        let _request = request;
        std::future::pending::<()>().await;
    });
    assert_eq!(coordinator.active_count().unwrap(), 1);
    drop(runtime);
    assert_eq!(coordinator.active_count().unwrap(), 0);
}

/// Outside a runtime nothing can time a hold, so it ends at once.
#[test]
fn a_timed_hold_outside_a_runtime_ends_at_once() {
    let (mut tsm, coordinator) = coordinated_tsm();
    let _registration = read(&mut tsm);
    tsm.close_coordinated().release_after(HOLD);
    assert_eq!(coordinator.active_count().unwrap(), 0);
}

/// A TSM dropped with transactions still open gives their leases back
/// itself, as before: nothing held them.
#[test]
fn a_dropped_tsm_still_gives_its_open_leases_back() {
    let coordinator = std::sync::Arc::new(
        bacnet_endpoint_core::coordinator::OutboundTransactionCoordinator::new(),
    );
    let mut tsm = Tsm::new_coordinated(TsmConfig::default(), std::sync::Arc::clone(&coordinator));
    let _registration = read(&mut tsm);
    drop(tsm);
    assert_eq!(coordinator.active_count().unwrap(), 0);
}

// One request dropped by its caller (#3037).

/// The transaction of a request whose caller dropped it ends at once, and
/// its invoke ID stays leased, on the coordinator's record, for the hold
/// from the request's end: to the tick, and free from then on.
#[tokio::test(start_paused = true)]
async fn a_dropped_requests_invoke_id_is_held_for_the_hold_from_its_end() {
    let (mut tsm, coordinator) = coordinated_tsm();
    let (invoke_id, request) = read(&mut tsm);
    let super::super::TransactionRegistration {
        owner,
        mut response,
        progress,
    } = request;

    assert!(tsm.end_dropped_transaction(PEER, invoke_id, &owner));
    assert_eq!(tsm.pending_count(), 0);
    assert!(matches!(response.try_recv(), Err(TryRecvError::Closed)));
    assert_eq!(coordinator.active_count().unwrap(), 1);
    assert_eq!(coordinator.held_count(), 1, "on the record");

    // A send of the request still holds an owner: no timer yet.
    drop((response, progress));
    tokio::time::sleep(HOLD * 10).await;
    assert_eq!(coordinator.active_count().unwrap(), 1, "a send borrows it");

    drop(owner);
    tokio::time::sleep(HOLD - Duration::from_millis(1)).await;
    assert_eq!(coordinator.active_count().unwrap(), 1, "held to the end");
    tokio::time::sleep(Duration::from_millis(1)).await;
    tokio::task::yield_now().await;
    assert_eq!(coordinator.active_count().unwrap(), 0);
    assert_eq!(coordinator.held_count(), 0);
}

/// While a dropped request's hold lasts no role is leased its invoke ID,
/// however many it leases; the hold's end gives it back.
#[tokio::test(start_paused = true)]
async fn no_role_is_leased_a_dropped_requests_invoke_id_while_it_is_held() {
    let (mut tsm, coordinator) = coordinated_tsm();
    let (held_id, request) = read(&mut tsm);
    assert!(tsm.end_dropped_transaction(PEER, held_id, &request.owner));
    drop(request);

    let others: Vec<u8> = (0..255).map(|_| lease(&coordinator).unwrap()).collect();
    assert!(!others.contains(&held_id));
    assert_eq!(lease(&coordinator), Err(ReserveError::Exhausted));

    tokio::time::sleep(HOLD).await;
    tokio::task::yield_now().await;
    assert_eq!(lease(&coordinator), Ok(held_id));
}

/// The cleanup of a request dropped after its answer came finds nothing to
/// hold: the answer gave the invoke ID back, and a later transaction keyed
/// the same, which the cleanup's owner doesn't name, is left alone.
#[test]
fn a_dropped_requests_cleanup_after_its_answer_holds_nothing() {
    let (mut tsm, coordinator) = coordinated_tsm();
    let (invoke_id, answered) = read(&mut tsm);
    tsm.complete_transaction_for_owner(
        PEER,
        invoke_id,
        &answered.owner,
        Some(ConfirmedServiceChoice::READ_PROPERTY),
        super::super::TsmResponse::SimpleAck,
    );
    assert_eq!(
        coordinator.active_count().unwrap(),
        0,
        "the answer released it"
    );
    assert!(!tsm.end_dropped_transaction(PEER, invoke_id, &answered.owner));
    assert_eq!(coordinator.active_count().unwrap(), 0);
    assert_eq!(coordinator.held_count(), 0);

    let mut later = super::super::test_support::register_on(
        &mut tsm,
        PEER,
        CanonicalPeer::direct(PEER),
        invoke_id,
        ConfirmedServiceChoice::READ_PROPERTY,
        false,
    );
    assert!(!tsm.end_dropped_transaction(PEER, invoke_id, &answered.owner));
    assert_eq!(tsm.pending_count(), 1, "the later transaction is open");
    assert!(matches!(
        later.response.try_recv(),
        Err(TryRecvError::Empty)
    ));
    assert_eq!(coordinator.active_count().unwrap(), 1);
    assert_eq!(coordinator.held_count(), 0);
}

/// A dropped request's hold is let go of by its exact lease: once the
/// node's link has stopped and released it, a later lease of the same
/// invoke ID outlives the hold's timer.
#[tokio::test(start_paused = true)]
async fn a_dropped_requests_hold_leaves_a_later_lease_of_its_invoke_id_alone() {
    let (mut tsm, coordinator) = coordinated_tsm();
    let (invoke_id, request) = read(&mut tsm);
    assert!(tsm.end_dropped_transaction(PEER, invoke_id, &request.owner));

    coordinator.link_stopped();
    assert_eq!(coordinator.active_count().unwrap(), 0, "the link's stop");
    let taken: Vec<u8> = (0..256).map(|_| lease(&coordinator).unwrap()).collect();
    assert!(taken.contains(&invoke_id));

    drop(request);
    tokio::time::sleep(HOLD * 2).await;
    tokio::task::yield_now().await;
    assert_eq!(coordinator.active_count().unwrap(), 256);
}

/// A dropped request's timer that is waiting ends when the node's link
/// stops, and the invoke ID is free there and then.
#[tokio::test(start_paused = true)]
async fn a_dropped_requests_hold_ends_with_the_nodes_link() {
    let (mut tsm, coordinator) = coordinated_tsm();
    let (invoke_id, request) = read(&mut tsm);
    assert!(tsm.end_dropped_transaction(PEER, invoke_id, &request.owner));
    drop(request);
    tokio::task::yield_now().await;
    assert_eq!(coordinator.active_count().unwrap(), 1);

    let asked = tokio::time::Instant::now();
    coordinator.link_stopped();
    assert_eq!(coordinator.active_count().unwrap(), 0);
    assert_eq!(tokio::time::Instant::now(), asked);
}

/// Outside a runtime nothing can time a dropped request's hold, so its
/// invoke ID goes back at once.
#[test]
fn a_dropped_requests_hold_outside_a_runtime_ends_at_once() {
    let (mut tsm, coordinator) = coordinated_tsm();
    let (invoke_id, request) = read(&mut tsm);
    assert!(tsm.end_dropped_transaction(PEER, invoke_id, &request.owner));
    assert_eq!(coordinator.active_count().unwrap(), 0);
    assert_eq!(coordinator.held_count(), 0);
}
