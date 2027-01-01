use super::*;
use crate::device_communication_control::DeviceCommunicationControlAuthorizationContext;
use crate::mutation::{MutationService, MutationTarget, MutationTrust};
use bacnet_services::audit::AuditNotificationRequest;
use bacnet_services::life_safety::LifeSafetyOperationRequest;
use bacnet_services::object_mgmt::DeleteObjectRequest;
use bacnet_transport::port::TransportProvenance;
use bacnet_types::MacAddr;
use bacnet_types::enums::{ConfirmedServiceChoice, LifeSafetyOperation, ObjectType};
use bacnet_types::primitives::ObjectIdentifier;

struct Defaults;
impl ServerPolicy for Defaults {}

fn oid() -> ObjectIdentifier {
    ObjectIdentifier::new(ObjectType::AUDIT_LOG, 1).unwrap()
}

fn mutation() -> MutationAuthorizationContext {
    MutationAuthorizationContext {
        source_mac: MacAddr::from_slice(&[1]),
        source_network: None,
        provenance: TransportProvenance::unverified(),
        trust: MutationTrust::Unverified,
        invoke_id: Some(1),
        service_choice: MutationService::Confirmed(ConfirmedServiceChoice::DELETE_OBJECT),
        target: MutationTarget::DeleteObject(DeleteObjectRequest {
            object_identifier: oid(),
        }),
    }
}

fn life_safety() -> LifeSafetyOperationAuthorizationContext {
    LifeSafetyOperationAuthorizationContext {
        source_mac: MacAddr::from_slice(&[1]),
        source_network: None,
        provenance: TransportProvenance::unverified(),
        invoke_id: 1,
        request: LifeSafetyOperationRequest {
            requesting_process_identifier: 1,
            requesting_source: String::new(),
            request: LifeSafetyOperation::RESET,
            object_identifier: None,
        },
    }
}

fn audit() -> AuditNotificationAuthorizationContext {
    AuditNotificationAuthorizationContext {
        source_mac: MacAddr::from_slice(&[1]),
        source_network: None,
        provenance: TransportProvenance::unverified(),
        invoke_id: 1,
        audit_log_sink: oid(),
        request: AuditNotificationRequest {
            notifications: Vec::new(),
        },
    }
}

fn unconfirmed_audit() -> UnconfirmedAuditNotificationAuthorizationContext {
    UnconfirmedAuditNotificationAuthorizationContext {
        source_mac: MacAddr::from_slice(&[1]),
        source_network: None,
        provenance: TransportProvenance::unverified(),
        audit_log_sink: oid(),
        request: AuditNotificationRequest {
            notifications: Vec::new(),
        },
    }
}

fn dcc() -> DeviceCommunicationControlAuthorizationContext {
    DeviceCommunicationControlAuthorizationContext {
        source_mac: MacAddr::from_slice(&[1]),
        source_network: None,
        provenance: TransportProvenance::unverified(),
        invoke_id: 1,
        requested_state: crate::server::DccState::DisableInitiation,
        duration_minutes: Some(5),
    }
}

/// Each decision as `policy` answers it.
fn decisions(policy: &dyn ServerPolicy) -> [bool; 5] {
    [
        policy.authorize_mutation(&mutation()),
        policy.authorize_life_safety_operation(&life_safety()),
        policy.authorize_device_communication_control(&dcc()),
        policy.authorize_audit_notification(&audit()),
        policy.authorize_unconfirmed_audit_notification(&unconfirmed_audit()),
    ]
}

#[test]
fn defaults_allow_mutations_and_dcc_and_deny_the_rest() {
    assert_eq!(decisions(&Defaults), [true, false, true, false, false]);
    assert_eq!(
        decisions(&FnPolicy::new()),
        [true, false, true, false, false]
    );
    assert_eq!(mutation().principal(), None);
    assert_eq!(dcc().principal(), None);
    #[cfg(feature = "sc-tls")]
    {
        // Unverified provenance has no certificate either (#1965).
        assert!(mutation().certificate().is_none());
        assert!(mutation().forwarding_peer_certificate().is_none());
        assert!(life_safety().certificate().is_none());
        assert!(dcc().certificate().is_none());
        assert!(audit().certificate().is_none());
        assert!(unconfirmed_audit().forwarding_peer_certificate().is_none());
    }
    assert_eq!(life_safety().principal(), None);
    assert_eq!(audit().principal(), None);
    assert_eq!(unconfirmed_audit().principal(), None);
}

#[test]
fn each_closure_decides_only_its_own_service() {
    let flipped = FnPolicy::new()
        .mutation(|_| false)
        .life_safety_operation(|_| true)
        .device_communication_control(|_| false)
        .audit_notification(|_| true)
        .unconfirmed_audit_notification(|_| true);
    assert_eq!(decisions(&flipped), [false, true, false, true, true]);
    let one = FnPolicy::new().audit_notification(|_| true);
    assert_eq!(decisions(&one), [true, false, true, true, false]);
    assert_eq!(
        format!("{one:?}"),
        "FnPolicy { inline: false, mutation: false, life_safety_operation: false, \
         device_communication_control: false, audit_notification: true, \
         unconfirmed_audit_notification: false, sc_port_change: false }"
    );
}

#[test]
fn shared_and_boxed_policies_forward_every_decision() {
    let flipped = || {
        FnPolicy::new()
            .mutation(|_| false)
            .life_safety_operation(|_| true)
            .device_communication_control(|_| false)
    };
    let shared: Arc<dyn ServerPolicy> = Arc::new(flipped());
    let boxed: Box<dyn ServerPolicy> = Box::new(flipped());
    let concrete = Arc::new(flipped());
    for policy in [&shared as &dyn ServerPolicy, &boxed, &concrete] {
        assert_eq!(decisions(policy), [false, true, false, false, false]);
        assert!(policy.decides_mutations());
    }
    assert!(Defaults.decides_mutations());
    assert!(!FnPolicy::new().decides_mutations());
    assert!(!Arc::new(FnPolicy::new().audit_notification(|_| true)).decides_mutations());
}

/// Only a policy that says so is asked on the request task (#2049): the
/// trait's default, `FnPolicy` and the shared and boxed forms all keep the
/// pool until told otherwise.
#[test]
fn only_a_declared_policy_decides_inline() {
    assert!(!Defaults.decides_inline());
    assert!(!FnPolicy::new().mutation(|_| true).decides_inline());
    let inline = || FnPolicy::new().mutation(|_| true).inline();
    let shared: Arc<dyn ServerPolicy> = Arc::new(inline());
    let boxed: Box<dyn ServerPolicy> = Box::new(inline());
    for policy in [&shared as &dyn ServerPolicy, &boxed, &Arc::new(inline())] {
        assert!(policy.decides_inline());
        assert!(policy.decides_mutations());
    }
    let pooled: Arc<dyn ServerPolicy> = Arc::new(FnPolicy::new().mutation(|_| true));
    assert!(!Box::new(pooled).decides_inline());
    assert!(format!("{:?}", inline()).starts_with("FnPolicy { inline: true, mutation: true,"));
}

/// Whether a policy decides BACnet/SC port changes (#2852): one of the
/// application's own does unless it says not, closures only with one for
/// them, and shared or boxed as it does alone.
#[test]
fn a_policy_says_whether_it_decides_sc_port_changes() {
    assert!(Defaults.decides_sc_port_changes());
    assert!(!FnPolicy::new().mutation(|_| true).decides_sc_port_changes());
    let decides = FnPolicy::new().sc_port_change(|_| false);
    assert!(decides.decides_sc_port_changes());
    for (policy, says) in [(FnPolicy::new(), false), (decides, true)] {
        let shared: Arc<dyn ServerPolicy> = Arc::new(policy.clone());
        assert_eq!(shared.decides_sc_port_changes(), says);
        assert_eq!(Arc::new(shared).decides_sc_port_changes(), says);
        let boxed: Box<dyn ServerPolicy> = Box::new(policy);
        assert_eq!(boxed.decides_sc_port_changes(), says);
        assert_eq!(Box::new(boxed).decides_sc_port_changes(), says);
    }
}
