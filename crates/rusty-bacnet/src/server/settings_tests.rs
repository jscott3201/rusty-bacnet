//! The shared server-keyword parser (#2617): `BACnetServer()`'s defaults
//! are the Rust server's, each keyword group refuses what the constructor
//! refused before the parser was shared, and `mutation_policy="read_only"`
//! is the read-only stance, not `"deny_all"`.

use super::*;
use bacnet_server::ServerPolicy;
use bacnet_server::mutation::{
    MutationAuthorizationContext, MutationPolicy, MutationService, MutationTarget, MutationTrust,
};
use bacnet_services::cov::SubscribeCOVRequest;
use bacnet_services::object_mgmt::DeleteObjectRequest;
use bacnet_services::write_property::WritePropertyRequest;
use bacnet_transport::port::TransportProvenance;
use bacnet_types::MacAddr;
use bacnet_types::enums::{ConfirmedServiceChoice, ObjectType, PropertyIdentifier};
use bacnet_types::primitives::ObjectIdentifier;
use pyo3::exceptions::{PyTypeError, PyValueError};

/// The server keywords at `BACnetServer()`'s defaults, `mutation_policy`
/// as given.
fn args<'a, 'py>(mutation_policy: MutationSetting) -> ServerKeywordArgs<'a, 'py> {
    ServerKeywordArgs {
        mutation_policy,
        dcc_password: None,
        dcc_policy: "deny_all",
        dcc_source_restriction: None,
        dcc_disable_rate_limit: None,
        reinit_password: None,
        password_throttle: None,
        on_reinitialize: None,
        after_reinitialize: None,
        budgets: BudgetKeywords {
            max_confirmed_in_flight: 64,
            max_unconfirmed_in_flight: 32,
            max_confirmed_in_flight_per_peer: 16,
            max_unconfirmed_in_flight_per_peer: 8,
            confirmed_recovery_reserve: 4,
            max_recovery_in_flight_per_peer: 1,
            max_segmented_responses_per_peer: 8,
            rpm_max_result_elements: 256,
            rpm_max_service_ack_bytes: 16384,
            alarm_summary_max_objects: 4096,
            alarm_summary_max_service_ack_bytes: 16384,
            enrollment_summary_max_objects: 4096,
            enrollment_summary_max_service_ack_bytes: 16384,
            atomic_read_file_max_requested_stream_octets: 16384,
            atomic_read_file_max_requested_records: 256,
            atomic_read_file_max_service_ack_bytes: 16384,
            atomic_write_file_max_stream_payload_octets: 16384,
            atomic_write_file_max_records: 256,
            atomic_write_file_max_record_payload_bytes: 16384,
            read_range_max_returned_items: 256,
            read_range_max_service_ack_bytes: 16384,
            event_information_max_objects: 4096,
            event_information_max_returned_summaries: 256,
            event_information_max_service_ack_bytes: 16384,
        },
        cov_policy: None,
        time_sync_policy: None,
        utc_offset_minutes: 0,
        daylight_savings: false,
        clock_zone_writable: false,
    }
}

/// Every setting but the callables, which have no equality.
fn assert_same(left: &ServerSettings, right: &ServerSettings) {
    assert_eq!(left.mutation.mode, right.mutation.mode);
    assert_eq!(left.mutation.read_only, right.mutation.read_only);
    assert_eq!(
        left.mutation.callback.is_some(),
        right.mutation.callback.is_some()
    );
    assert_eq!(left.dcc_password, right.dcc_password);
    assert_eq!(left.dcc_policy, right.dcc_policy);
    assert_eq!(left.dcc_source_restriction, right.dcc_source_restriction);
    assert_eq!(left.dcc_disable_rate_limit, right.dcc_disable_rate_limit);
    assert_eq!(left.reinit_password, right.reinit_password);
    assert_eq!(left.password_throttle, right.password_throttle);
    assert_eq!(left.reinitialize.is_some(), right.reinitialize.is_some());
    assert_eq!(left.budgets, right.budgets);
    assert_eq!(left.cov_policy, right.cov_policy);
    assert_eq!(left.time_sync_policy, right.time_sync_policy);
    assert_eq!(left.clock_zone, right.clock_zone);
    assert_eq!(left.clock_zone_writable, right.clock_zone_writable);
}

/// `BACnetServer.bip(device_instance)`, made through Python so its signature's
/// defaults are the ones read, runs the Rust server's settings: what the
/// default `ServerSettings` says, and what a node given no server
/// keywords will run.
#[test]
fn a_default_bacnet_server_runs_the_rust_servers_settings() {
    Python::initialize();
    Python::attach(|py| {
        let made = py
            .get_type::<crate::server::BACnetServer>()
            .call_method1("bip", (2617,))
            .unwrap();
        let server = made
            .extract::<PyRef<'_, crate::server::BACnetServer>>()
            .unwrap();
        assert_same(&server.settings, &ServerSettings::default());
        // The tests' copy of the signature's defaults reads the same.
        assert_same(
            &args(MutationSetting::default()).parse().unwrap(),
            &ServerSettings::default(),
        );
    });
}

/// Each keyword group raises what `BACnetServer` raised for it before
/// the parser was shared.
#[test]
fn each_group_refuses_as_bacnet_server_did() {
    Python::initialize();
    Python::attach(|py| {
        let unknown_key = pyo3::types::PyDict::new(py);
        unknown_key.set_item("no_such_key", 1).unwrap();
        let not_callable = 3_i32.into_pyobject(py).unwrap().into_any();
        let callable = py.eval(c"lambda request: True", None, None).unwrap();
        type Refusal = fn(PyErr, Python<'_>) -> bool;
        let value_error: Refusal = |error, py| error.is_instance_of::<PyValueError>(py);
        let type_error: Refusal = |error, py| error.is_instance_of::<PyTypeError>(py);
        let cases: Vec<(&str, ServerKeywordArgs<'_, '_>, Refusal)> = vec![
            (
                "an unknown dcc_policy",
                ServerKeywordArgs {
                    dcc_policy: "allow_everyone",
                    ..args(MutationSetting::default())
                },
                value_error,
            ),
            (
                "require_password with no dcc_password",
                ServerKeywordArgs {
                    dcc_policy: "require_password",
                    ..args(MutationSetting::default())
                },
                value_error,
            ),
            (
                "a reinit_password of 21 characters",
                ServerKeywordArgs {
                    reinit_password: Some("x".repeat(21)),
                    ..args(MutationSetting::default())
                },
                value_error,
            ),
            (
                "after_reinitialize without on_reinitialize",
                ServerKeywordArgs {
                    after_reinitialize: Some(&callable),
                    ..args(MutationSetting::default())
                },
                value_error,
            ),
            (
                "an on_reinitialize that is not callable",
                ServerKeywordArgs {
                    on_reinitialize: Some(&not_callable),
                    ..args(MutationSetting::default())
                },
                type_error,
            ),
            (
                "no confirmed requests in flight",
                ServerKeywordArgs {
                    budgets: BudgetKeywords {
                        max_confirmed_in_flight: 0,
                        ..args(MutationSetting::default()).budgets
                    },
                    ..args(MutationSetting::default())
                },
                value_error,
            ),
            (
                "a cov_policy key it doesn't have",
                ServerKeywordArgs {
                    cov_policy: Some(&unknown_key),
                    ..args(MutationSetting::default())
                },
                type_error,
            ),
            (
                "a time_sync_policy key it doesn't have",
                ServerKeywordArgs {
                    time_sync_policy: Some(&unknown_key),
                    ..args(MutationSetting::default())
                },
                type_error,
            ),
            (
                "a password_throttle key it doesn't have",
                ServerKeywordArgs {
                    password_throttle: Some(&unknown_key),
                    ..args(MutationSetting::default())
                },
                type_error,
            ),
            (
                "a UTC offset off the quarter hour",
                ServerKeywordArgs {
                    utc_offset_minutes: 7,
                    ..args(MutationSetting::default())
                },
                value_error,
            ),
        ];
        for (case, given, expected) in cases {
            let Err(error) = given.parse() else {
                panic!("{case}: refused by BACnetServer(), so by the shared parser");
            };
            assert!(expected(error, py), "{case}");
        }
    });
}

fn mutation_policy(name: &str) -> MutationSetting {
    Python::initialize();
    Python::attach(|py| {
        let value = pyo3::types::PyString::new(py, name).into_any();
        crate::mutation_policy::parse(&value).unwrap()
    })
}

fn asking(target: MutationTarget, service: ConfirmedServiceChoice) -> MutationAuthorizationContext {
    MutationAuthorizationContext {
        source_mac: MacAddr::from_slice(&[1]),
        source_network: None,
        provenance: TransportProvenance::unverified(),
        trust: MutationTrust::Unverified,
        invoke_id: Some(1),
        service_choice: MutationService::Confirmed(service),
        target,
    }
}

fn analog_input() -> ObjectIdentifier {
    ObjectIdentifier::new(ObjectType::ANALOG_INPUT, 1).unwrap()
}

/// A write, a delete and a COV subscription, each with whether the
/// read-only stance lets it through.
fn requests() -> Vec<(MutationAuthorizationContext, bool)> {
    vec![
        (
            asking(
                MutationTarget::WriteProperty(WritePropertyRequest {
                    object_identifier: analog_input(),
                    property_identifier: PropertyIdentifier::OUT_OF_SERVICE,
                    property_array_index: None,
                    property_value: vec![0x11],
                    priority: None,
                }),
                ConfirmedServiceChoice::WRITE_PROPERTY,
            ),
            false,
        ),
        (
            asking(
                MutationTarget::DeleteObject(DeleteObjectRequest {
                    object_identifier: analog_input(),
                }),
                ConfirmedServiceChoice::DELETE_OBJECT,
            ),
            false,
        ),
        (
            asking(
                MutationTarget::SubscribeCov(SubscribeCOVRequest {
                    subscriber_process_identifier: 1,
                    monitored_object_identifier: analog_input(),
                    issue_confirmed_notifications: Some(false),
                    lifetime: Some(60),
                }),
                ConfirmedServiceChoice::SUBSCRIBE_COV,
            ),
            true,
        ),
    ]
}

/// `"read_only"` installs a policy that refuses writes and deletes and
/// lets COV subscriptions through, deciding inline as
/// `read_only_server()`'s does, with or without the Audit sink's
/// decisions beside it. It decides mutations, as a node beside a source
/// Audit Reporter needs.
#[test]
fn read_only_lets_only_cov_subscriptions_through() {
    let setting = mutation_policy("read_only");
    assert_eq!(setting.mode, MutationPolicy::Permissive);
    assert!(setting.read_only);
    assert!(setting.decides_mutations());
    for audit_allow_all in [false, true] {
        let policy = crate::mutation_policy::server_policy(audit_allow_all, &setting, None)
            .expect("the read-only stance installs a policy");
        assert!(policy.decides_mutations());
        assert!(policy.decides_inline());
        for (context, allowed) in requests() {
            assert_eq!(
                policy.authorize_mutation(&context),
                allowed,
                "{} (audit_allow_all: {audit_allow_all})",
                context.target.kind()
            );
        }
    }
}

/// `"deny_all"` is not the read-only stance: its mode refuses every
/// mutation, COV subscriptions included, without asking a policy; and
/// `"permissive"` decides nothing.
#[test]
fn deny_all_and_permissive_are_not_read_only() {
    let deny_all = mutation_policy("deny_all");
    assert_eq!(deny_all.mode, MutationPolicy::DenyAll);
    assert!(!deny_all.read_only);
    assert!(deny_all.decides_mutations());
    assert!(crate::mutation_policy::server_policy(false, &deny_all, None).is_none());
    let permissive = mutation_policy("permissive");
    assert!(!permissive.read_only);
    assert!(!permissive.decides_mutations());
    assert!(crate::mutation_policy::server_policy(false, &permissive, None).is_none());
}

/// What the read-only stance answers for `target`, and the example of the
/// [`MutationTarget`] variant after it in one chain through every variant
/// (`None` after the last). One match, with no wildcard, holds both the
/// answers and the examples (#2617): a variant added to `MutationTarget`
/// stops this test building until its arm here gives its answer and the
/// example that follows it, and the arm before it hands on its example, so
/// no variant can have an answer without an example in the list.
fn read_only_case(target: &MutationTarget) -> (bool, Option<MutationTarget>) {
    use bacnet_server::mutation::WriteGroupTarget;
    use bacnet_services::cov::SubscribeCOVPropertyRequest;
    use bacnet_services::cov_multiple::SubscribeCOVPropertyMultipleRequest;
    use bacnet_services::file::{AtomicWriteFileRequest, FileWriteAccessMethod};
    use bacnet_services::list_manipulation::ListElementRequest;
    use bacnet_services::object_mgmt::{CreateObjectRequest, ObjectSpecifier};
    use bacnet_services::wpm::WritePropertyAttempt;
    use bacnet_types::constructed::BACnetObjectPropertyReference;
    let list = || ListElementRequest {
        object_identifier: analog_input(),
        property_identifier: PropertyIdentifier::OUT_OF_SERVICE,
        property_array_index: None,
        list_of_elements: vec![0x11],
    };
    match target {
        MutationTarget::WriteProperty(_) => (
            false,
            Some(MutationTarget::WritePropertyMultiple(
                WritePropertyAttempt {
                    reference: BACnetObjectPropertyReference::new(
                        analog_input(),
                        PropertyIdentifier::OUT_OF_SERVICE.to_raw(),
                    ),
                    value: vec![0x11],
                    priority: None,
                },
            )),
        ),
        MutationTarget::WritePropertyMultiple(_) => (
            false,
            Some(MutationTarget::CreateObject(CreateObjectRequest {
                object_specifier: ObjectSpecifier::Type(ObjectType::ANALOG_VALUE),
                list_of_initial_values: Vec::new(),
            })),
        ),
        MutationTarget::CreateObject(_) => (
            false,
            Some(MutationTarget::DeleteObject(DeleteObjectRequest {
                object_identifier: analog_input(),
            })),
        ),
        MutationTarget::DeleteObject(_) => (false, Some(MutationTarget::AddListElement(list()))),
        MutationTarget::AddListElement(_) => {
            (false, Some(MutationTarget::RemoveListElement(list())))
        }
        MutationTarget::RemoveListElement(_) => (
            false,
            Some(MutationTarget::AtomicWriteFile(AtomicWriteFileRequest {
                file_identifier: ObjectIdentifier::new(ObjectType::FILE, 1).unwrap(),
                access: FileWriteAccessMethod::Stream {
                    file_start_position: 0,
                    file_data: vec![1],
                },
            })),
        ),
        MutationTarget::AtomicWriteFile(_) => (
            false,
            Some(MutationTarget::SubscribeCov(SubscribeCOVRequest {
                subscriber_process_identifier: 1,
                monitored_object_identifier: analog_input(),
                issue_confirmed_notifications: Some(false),
                lifetime: Some(60),
            })),
        ),
        MutationTarget::SubscribeCov(_) => (
            true,
            Some(MutationTarget::SubscribeCovProperty(
                SubscribeCOVPropertyRequest {
                    subscriber_process_identifier: 1,
                    monitored_object_identifier: analog_input(),
                    issue_confirmed_notifications: Some(false),
                    lifetime: Some(60),
                    monitored_property_identifier: PropertyIdentifier::PRESENT_VALUE,
                    monitored_property_array_index: None,
                    cov_increment: None,
                },
            )),
        ),
        MutationTarget::SubscribeCovProperty(_) => (
            true,
            Some(MutationTarget::SubscribeCovPropertyMultiple(
                SubscribeCOVPropertyMultipleRequest {
                    subscriber_process_identifier: 1,
                    issue_confirmed_notifications: false,
                    lifetime: Some(60),
                    max_notification_delay: None,
                    list_of_cov_subscription_specifications: Vec::new(),
                },
            )),
        ),
        MutationTarget::SubscribeCovPropertyMultiple(_) => (
            true,
            Some(MutationTarget::WriteGroup(WriteGroupTarget {
                channel: ObjectIdentifier::new(ObjectType::CHANNEL, 1).unwrap(),
                group_number: 1,
                channel_number: 1,
                priority: 16,
                value: vec![0x11],
                inhibit_delay: false,
            })),
        ),
        MutationTarget::WriteGroup(_) => (false, None),
    }
}

/// The chain [`read_only_case`] runs, from a WriteProperty: one example of
/// each variant, none twice.
fn every_target() -> Vec<MutationTarget> {
    let mut targets = vec![MutationTarget::WriteProperty(WritePropertyRequest {
        object_identifier: analog_input(),
        property_identifier: PropertyIdentifier::OUT_OF_SERVICE,
        property_array_index: None,
        property_value: vec![0x11],
        priority: None,
    })];
    while let (_, Some(next)) = read_only_case(targets.last().unwrap()) {
        assert!(
            targets.iter().all(|seen| seen.kind() != next.kind()),
            "the chain comes back to {}",
            next.kind()
        );
        targets.push(next);
    }
    targets
}

/// `"read_only"` answers every mutation target as
/// `bacnet_endpoint::read_only_server()` does: both ask
/// `bacnet_endpoint::read_only_allows`, and both are held here to the
/// answers written out per variant, so either drifting fails.
#[test]
fn read_only_answers_every_target_as_read_only_server_does() {
    let targets = every_target();
    // Every variant today: a chain cut short by an early `None` would drop
    // the variants after it, and fail here.
    assert_eq!(targets.len(), 11);
    let setting = mutation_policy("read_only");
    for audit_allow_all in [false, true] {
        let policy =
            crate::mutation_policy::server_policy(audit_allow_all, &setting, None).unwrap();
        for target in &targets {
            let (expected, _) = read_only_case(target);
            assert_eq!(
                bacnet_endpoint::read_only_allows(target),
                expected,
                "read_only_server: {}",
                target.kind()
            );
            let context = asking(target.clone(), ConfirmedServiceChoice::WRITE_PROPERTY);
            assert_eq!(
                policy.authorize_mutation(&context),
                expected,
                "\"read_only\": {} (audit_allow_all: {audit_allow_all})",
                target.kind()
            );
        }
    }
}
