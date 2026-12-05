//! Coordinated TSMs and registrations for the TSM's and the client's unit
//! tests: every transaction leases its invoke ID from the node's
//! coordinator, as a running client's do (#2924).

use std::sync::Arc;

use bacnet_endpoint_core::coordinator::{CanonicalPeer, OutboundTransactionCoordinator};
use bacnet_types::MacAddr;
use bacnet_types::enums::ConfirmedServiceChoice;

use super::{TransactionRegistration, Tsm, TsmConfig};

/// A TSM leasing from a coordinator of its own, and that coordinator.
pub(crate) fn coordinated_tsm() -> (Tsm, Arc<OutboundTransactionCoordinator>) {
    let coordinator = Arc::new(OutboundTransactionCoordinator::new());
    (
        Tsm::new_coordinated(TsmConfig::default(), Arc::clone(&coordinator)),
        coordinator,
    )
}

/// Register a transaction to `mac`, answered by `peer`: the invoke ID the
/// coordinator leased it, and the registration.
pub(crate) fn register(
    tsm: &mut Tsm,
    mac: &[u8],
    peer: CanonicalPeer,
    service: ConfirmedServiceChoice,
    segmented: bool,
) -> (u8, TransactionRegistration) {
    tsm.register_coordinated_transaction_with_progress(
        MacAddr::from_slice(mac),
        peer,
        service,
        segmented,
    )
    .unwrap()
}

/// [`register`] on invoke ID `invoke_id`, which must be free. The
/// coordinator hands IDs out in turn, so registrations are made and
/// cancelled until its turn comes round.
pub(crate) fn register_on(
    tsm: &mut Tsm,
    mac: &[u8],
    peer: CanonicalPeer,
    invoke_id: u8,
    service: ConfirmedServiceChoice,
    segmented: bool,
) -> TransactionRegistration {
    for _ in 0..=u8::MAX {
        let (leased, registration) = register(tsm, mac, peer.clone(), service, segmented);
        if leased == invoke_id {
            return registration;
        }
        assert!(tsm.cancel_transaction_for_owner(mac, leased, &registration.owner));
    }
    panic!("invoke ID {invoke_id} is held");
}
