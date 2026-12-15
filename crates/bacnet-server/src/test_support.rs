//! Hooks for other crates' tests (feature `test-support`), as
//! `bacnet_transport::test_transport` is for the shared test transport. Not
//! for production builds, and outside this crate's semver promise.

use std::sync::Arc;

use bacnet_encoding::apdu::Apdu;
use bacnet_encoding::npdu::NpduAddress;
use bacnet_endpoint_core::coordinator::OutboundTransactionCoordinator;
use tokio::task::JoinError;

use crate::host::NotificationTransactions;
pub use crate::network_number::control_writers_requested;

/// A notification pool that leases from `coordinator`, as a node's does,
/// for a test that runs a source Audit without a server.
pub fn notification_pool(
    coordinator: Arc<OutboundTransactionCoordinator>,
) -> Arc<NotificationTransactions> {
    NotificationTransactions::with_coordinator(coordinator)
}

/// Close `pool` as the server's stop does: no lease, permit or worker is
/// taken from then on, and every running worker is aborted.
pub fn close_notifications(pool: &NotificationTransactions) {
    pool.close();
}

/// Hand `pool` a terminal answer to one of its leases, as the server's
/// dispatch does: whether a lease took it.
pub fn admit_notification_answer(
    pool: &NotificationTransactions,
    immediate_source: &[u8],
    routed_source: Option<&NpduAddress>,
    local_network: Option<u16>,
    apdu: &Apdu,
) -> bool {
    pool.admit_terminal(immediate_source, routed_source, local_network, apdu)
}

/// Join the next of `pool`'s workers to end, as the server's dispatch does:
/// `None` once the pool is closed and every worker has been joined.
pub async fn join_notification_worker(
    pool: &NotificationTransactions,
) -> Option<Result<(), JoinError>> {
    pool.join_next().await
}
