//! The same-holder rule of the direct registry (#2954), step by step: who
//! may replace an established member by its Device UUID, what a reservation
//! alone can do, and how the rule reads across the accepted and dialled
//! roles. The listener's side runs over real TLS in
//! `sc_tls/direct_same_holder_tests.rs`.
use super::*;

const LOCAL_UUID: Uuid = [9; 16];
const LOCAL_VMAC: Vmac = [0xaa; 6];
const UUID: Uuid = [7; 16];
const VMAC: Vmac = [0x22; 6];
const OTHER_VMAC: Vmac = [0x23; 6];

fn holder(octet: u8) -> Option<ScPrincipal> {
    Some(ScPrincipal::from_leaf_sha256([octet; 32]))
}

fn reserve(
    registry: &Arc<DirectMembership>,
    vmac: Vmac,
    holder: Option<ScPrincipal>,
    role: DirectRole,
) -> Result<Reservation, Refusal> {
    let claim = Claim {
        uuid: UUID,
        vmac,
        holder,
    };
    registry.reserve(claim, LOCAL_UUID, LOCAL_VMAC, role, 4)
}

fn refusal(reserved: Result<Reservation, Refusal>) -> Refusal {
    reserved.err().expect("the claim is refused")
}

#[test]
fn another_holder_cannot_replace_an_established_member() {
    let registry = Arc::new(DirectMembership::default());
    let incumbent = reserve(&registry, VMAC, holder(1), DirectRole::Accepted)
        .unwrap()
        .commit();
    for vmac in [VMAC, OTHER_VMAC] {
        for other in [holder(2), None] {
            assert_eq!(
                refusal(reserve(&registry, vmac, other, DirectRole::Accepted)),
                Refusal::OtherHolder
            );
        }
    }
    assert!(incumbent.is_current());
    assert!(!*incumbent.retirement().borrow());
    assert!(registry.route(&VMAC).is_some());
    assert_eq!(registry.current_generations(), [incumbent.generation]);
}

#[test]
fn the_same_holder_replaces_its_member_with_either_vmac() {
    for vmac in [VMAC, OTHER_VMAC] {
        let registry = Arc::new(DirectMembership::default());
        let old = reserve(&registry, VMAC, holder(1), DirectRole::Accepted)
            .unwrap()
            .commit();
        let new = reserve(&registry, vmac, holder(1), DirectRole::Accepted)
            .unwrap()
            .commit();
        assert!(!old.is_current() && *old.retirement().borrow());
        assert!(new.is_current());
        assert!(registry.route(&vmac).is_some());
        assert_eq!(registry.current_generations(), [new.generation]);
    }
}

/// A reservation retires nothing and proves nothing to later claims: while
/// one is held, every other claim on its UUID waits (`Busy`), whoever
/// holds it; only the commit makes its holder the one later claims are
/// compared with.
#[test]
fn a_reservation_alone_neither_retires_nor_binds() {
    let registry = Arc::new(DirectMembership::default());
    // Nobody holds the UUID: the first claim reserves it.
    let first = reserve(&registry, VMAC, holder(2), DirectRole::Accepted).unwrap();
    assert_eq!(
        refusal(reserve(&registry, VMAC, holder(1), DirectRole::Accepted)),
        Refusal::Busy
    );
    // Dropped uncommitted, it leaves no trace.
    drop(first);
    let member = reserve(&registry, VMAC, holder(1), DirectRole::Accepted)
        .unwrap()
        .commit();
    // The member's own reconnection holds a reservation: another holder is
    // refused for the established member, not told to wait, and the member
    // stays until that reservation commits.
    let reconnect = reserve(&registry, OTHER_VMAC, holder(1), DirectRole::Accepted).unwrap();
    assert_eq!(
        refusal(reserve(&registry, VMAC, holder(2), DirectRole::Accepted)),
        Refusal::OtherHolder
    );
    assert!(member.is_current());
    let replaced = reconnect.commit();
    assert!(!member.is_current() && replaced.is_current());
    assert_eq!(
        refusal(reserve(&registry, VMAC, holder(2), DirectRole::Accepted)),
        Refusal::OtherHolder
    );
}

/// The first holder to commit keeps the UUID until its connection ends;
/// then another holder may take it. This is the wait a renewed certificate
/// sits out while its old connection is still held.
#[test]
fn another_holder_takes_the_uuid_once_the_member_is_gone() {
    let registry = Arc::new(DirectMembership::default());
    let old = reserve(&registry, VMAC, holder(1), DirectRole::Accepted)
        .unwrap()
        .commit();
    assert_eq!(
        refusal(reserve(&registry, VMAC, holder(2), DirectRole::Accepted)),
        Refusal::OtherHolder
    );
    old.retire();
    let renewed = reserve(&registry, VMAC, holder(2), DirectRole::Accepted)
        .unwrap()
        .commit();
    assert!(renewed.is_current());
}

/// Accepted and dialled connections share the registry and its routes, so
/// the rule holds between them in both directions. A dial through a custom
/// factory has no holder: it matches only another such dial.
#[test]
fn the_rule_holds_across_roles_and_for_dials_without_a_certificate() {
    use DirectRole::{Accepted, Outbound};
    for (incumbent_role, newcomer_role) in [(Outbound, Accepted), (Accepted, Outbound)] {
        let registry = Arc::new(DirectMembership::default());
        let incumbent = reserve(&registry, VMAC, holder(1), incumbent_role)
            .unwrap()
            .commit();
        for other in [holder(2), None] {
            assert_eq!(
                refusal(reserve(&registry, VMAC, other, newcomer_role)),
                Refusal::OtherHolder
            );
        }
        assert!(incumbent.is_current());
        let same = reserve(&registry, VMAC, holder(1), newcomer_role)
            .unwrap()
            .commit();
        assert!(!incumbent.is_current() && same.is_current());
    }
    let registry = Arc::new(DirectMembership::default());
    let custom = reserve(&registry, VMAC, None, Outbound).unwrap().commit();
    assert_eq!(
        refusal(reserve(&registry, VMAC, holder(1), Accepted)),
        Refusal::OtherHolder
    );
    assert!(custom.is_current());
    let again = reserve(&registry, OTHER_VMAC, None, Outbound)
        .unwrap()
        .commit();
    assert!(!custom.is_current() && again.is_current());
}

/// A VMAC an established member holds under another UUID stays refused as
/// a duplicate, also for that member's own holder.
#[test]
fn an_established_vmac_under_another_uuid_is_a_duplicate_for_every_holder() {
    let registry = Arc::new(DirectMembership::default());
    let incumbent = reserve(&registry, VMAC, holder(1), DirectRole::Accepted)
        .unwrap()
        .commit();
    for claimant in [holder(1), holder(2), None] {
        let claim = Claim {
            uuid: [8; 16],
            vmac: VMAC,
            holder: claimant,
        };
        let reserved = registry.reserve(claim, LOCAL_UUID, LOCAL_VMAC, DirectRole::Accepted, 4);
        assert_eq!(refusal(reserved), Refusal::DuplicateVmac);
    }
    assert!(incumbent.is_current());
}
