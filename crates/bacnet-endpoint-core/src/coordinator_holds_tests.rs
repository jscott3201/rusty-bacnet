//! The coordinator's record of held leases (#3024).

use bacnet_types::enums::ConfirmedServiceChoice;

use crate::host::LeaseHolds as _;

use super::super::{
    CanonicalPeer, LeaseMetadata, LeaseToken, OutboundTransactionCoordinator, TerminalPolicy,
};

fn lease(coordinator: &OutboundTransactionCoordinator) -> LeaseToken {
    coordinator
        .reserve(LeaseMetadata::requester(
            CanonicalPeer::direct(&[7]),
            ConfirmedServiceChoice::READ_PROPERTY,
            TerminalPolicy::EitherAck,
        ))
        .unwrap()
}

/// A hold changes nothing about the lease, which stays active until the
/// hold ends; ending it releases exactly the tokens named.
#[test]
fn a_held_lease_stays_active_until_its_hold_ends() {
    let coordinator = OutboundTransactionCoordinator::new();
    let (first, second) = (lease(&coordinator), lease(&coordinator));
    coordinator.hold(&[first]);
    coordinator.hold(&[second]);
    assert_eq!(
        (
            coordinator.active_count().unwrap(),
            coordinator.held_count()
        ),
        (2, 2)
    );

    coordinator.end_hold(&[first]);
    assert_eq!(
        (
            coordinator.active_count().unwrap(),
            coordinator.held_count()
        ),
        (1, 1)
    );
    coordinator.end_hold(&[second]);
    assert_eq!(
        (
            coordinator.active_count().unwrap(),
            coordinator.held_count()
        ),
        (0, 0)
    );
}

/// The link's stop releases every held lease, leaves the others, and a
/// hold begun after it releases at once. Ending a hold the stop already
/// ended touches no later lease of the same invoke ID.
#[test]
fn the_links_stop_releases_what_is_held_and_what_is_held_later() {
    let coordinator = OutboundTransactionCoordinator::new();
    let held = lease(&coordinator);
    let open = lease(&coordinator);
    coordinator.hold(&[held]);

    coordinator.link_stopped();
    assert_eq!(
        (
            coordinator.active_count().unwrap(),
            coordinator.held_count()
        ),
        (1, 0),
        "only the held lease went"
    );

    coordinator.hold(&[open]);
    assert_eq!(
        (
            coordinator.active_count().unwrap(),
            coordinator.held_count()
        ),
        (0, 0),
        "a hold after the stop releases at once"
    );

    let later: Vec<LeaseToken> = (0..256).map(|_| lease(&coordinator)).collect();
    assert!(
        later
            .iter()
            .any(|token| token.invoke_id() == held.invoke_id())
    );
    coordinator.end_hold(&[held, open]);
    assert_eq!(coordinator.active_count().unwrap(), 256);
}
