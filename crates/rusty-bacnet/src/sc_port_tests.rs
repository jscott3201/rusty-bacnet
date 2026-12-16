//! The BACnet/SC port keywords (#2852): what each refuses, and that the
//! policy callable decides every change to the port, denying on any
//! failure. Starts over real TLS are in `tests/test_sc_port_claim24.py`.

use super::*;
use bacnet_server::ServerPolicy;
use bacnet_server::mutation::MutationPolicy;
use bacnet_transport::port::TransportProvenance;
use bacnet_types::enums::NetworkPortCommand;

/// A request to change port 2, with every kind the gate asks about.
fn asked(kind: ScPortChangeKind) -> PyScPortChangeContext {
    PyScPortChangeContext {
        port: 2,
        kind,
        pending: vec![ScPortChangeKind::IssuerCertificate(2)],
        source_mac: MacAddr::from_slice(&[2, 0, 0, 0, 0, 9]),
        source_network: None,
        provenance: provenance_kind(&TransportProvenance::unverified()),
        principal: None,
        forwarding_peer_principal: None,
        invoke_id: 7,
    }
}

fn callable(py: Python<'_>, source: &std::ffi::CStr) -> PolicyCallable {
    let value = py.eval(source, None, None).unwrap();
    PolicyCallable::new(&value, SERVER_KEYWORDS[0])
}

/// The message of `error`, which must be a `T`.
fn message<T: pyo3::PyTypeInfo>(py: Python<'_>, error: PyErr) -> String {
    assert!(error.is_instance_of::<T>(py), "{error}");
    error.value(py).to_string()
}

#[test]
fn only_true_allows_and_the_context_names_the_change() {
    Python::initialize();
    Python::attach(|py| {
        let activate = || asked(ScPortChangeKind::Activate);
        for (source, allowed) in [
            (c"lambda change: True", true),
            (c"lambda change: False", false),
            (c"lambda change: 1", false),
            (c"lambda change: None", false),
            (c"lambda change: 1 / 0", false),
            (c"lambda: True", false),
            (
                c"lambda change: (change.port, change.kind, change.pending, change.invoke_id, \
                  change.source_mac, change.source_network, change.provenance, change.command) \
                  == (2, 'activate', ('issuer_certificate_2',), 7, b'\\x02\\0\\0\\0\\0\\x09', \
                  None, 'unverified', None)",
                true,
            ),
        ] {
            let policy = callable(py, source);
            assert_eq!(policy.ask(activate()), allowed, "{source:?}");
        }
        let names = callable(
            py,
            c"lambda change: change.kind in {'operational_certificate', 'issuer_certificate_1', \
              'direct_initiate', 'direct_accept'} or (change.kind, change.command) == \
              ('command', 9)",
        );
        for kind in [
            ScPortChangeKind::OperationalCertificate,
            ScPortChangeKind::IssuerCertificate(1),
            ScPortChangeKind::DirectInitiate,
            ScPortChangeKind::DirectAccept,
            ScPortChangeKind::Command(NetworkPortCommand::VALIDATE_CHANGES),
        ] {
            assert!(names.ask(asked(kind)), "{kind:?}");
        }
        assert_eq!(kind_name(ScPortChangeKind::Start), "other");
        // A slot no port has is never named as one that a callable may allow.
        assert_eq!(kind_name(ScPortChangeKind::IssuerCertificate(3)), "other");
    });
}

/// The policy a server installs: the callable decides the port's changes
/// and nothing else, off the runtime's threads; without one every change
/// is denied, under a `mutation_policy` callable too.
#[test]
fn the_callable_decides_the_port_s_changes_alone() {
    Python::initialize();
    Python::attach(|py| {
        let allow = Arc::new(callable(py, c"lambda change: True"));
        let permissive = MutationSetting::default();
        let policy = crate::mutation_policy::server_policy(false, &permissive, Some(&allow));
        let policy = policy.expect("a policy for the callable");
        assert!(!policy.decides_inline(), "a callable may block");
        assert!(
            !policy.decides_mutations(),
            "writes stay mutation_policy's to decide"
        );
        let mutations = MutationSetting {
            callback: Some(Arc::new(callable(py, c"lambda context: True"))),
            ..MutationSetting::default()
        };
        assert_eq!(mutations.mode, MutationPolicy::Permissive);
        let policy = crate::mutation_policy::server_policy(true, &mutations, None).unwrap();
        assert!(format!("{policy:?}").contains("sc_port_change: false"));
        assert!(crate::mutation_policy::server_policy(false, &permissive, None).is_none());
    });
}

#[test]
fn a_keyword_nothing_would_use_is_refused() {
    Python::initialize();
    Python::attach(|py| {
        let parse = |policy: &std::ffi::CStr, storage: Option<&str>| {
            let policy = py.eval(policy, None, None).unwrap();
            let policy = (!policy.is_none()).then_some(&policy).cloned();
            ScPortKeywords::parse(SERVER_KEYWORDS, policy.as_ref(), storage.map(str::to_owned))
        };
        let wrong = parse(c"'permissive'", None).err().unwrap();
        assert!(message::<PyValueError>(py, wrong).contains("'deny_all' or a callable"));
        let wrong = parse(c"3", None).err().unwrap();
        assert!(message::<PyTypeError>(py, wrong).contains("'deny_all' or a callable"));
        assert!(parse(c"None", Some("")).is_err(), "an empty path");

        let none = parse(c"None", None).unwrap();
        assert!(none.policy().is_none() && none.storage().is_none());
        none.check_port(false).unwrap();
        let permissive = MutationSetting::default();
        none.check_policy(ProtocolRevision::R22, &permissive)
            .unwrap();

        // "deny_all" given is a policy given, though no callable.
        let denied = parse(c"'deny_all'", None).unwrap();
        assert!(denied.policy().is_none());
        for policy in [denied, parse(c"lambda change: True", None).unwrap()] {
            let below = policy.check_policy(ProtocolRevision::R23, &permissive);
            let text = message::<PyValueError>(py, below.unwrap_err());
            assert!(text.contains("protocol_revision=24"), "{text}");
            policy
                .check_policy(ProtocolRevision::R24, &permissive)
                .unwrap();
            let text = message::<PyValueError>(py, policy.check_port(false).unwrap_err());
            assert!(text.starts_with("sc_port_change_policy "), "{text}");
            policy.check_port(true).unwrap();
        }
        // A policy that refuses every write leaves the callable unasked.
        let asked = parse(c"lambda change: True", None).unwrap();
        for setting in [
            MutationSetting {
                mode: MutationPolicy::DenyAll,
                ..MutationSetting::default()
            },
            MutationSetting {
                read_only: true,
                ..MutationSetting::default()
            },
        ] {
            let refused = asked.check_policy(ProtocolRevision::R24, &setting);
            let text = message::<PyValueError>(py, refused.unwrap_err());
            assert!(text.contains("would never be asked"), "{text}");
        }

        // Storage stands at any claim: a set stored at 24 still runs at 23.
        let stored = parse(c"None", Some("sc-port.bin")).unwrap();
        stored
            .check_policy(ProtocolRevision::R23, &permissive)
            .unwrap();
        assert!(stored.storage().unwrap().path().is_absolute());
        let text = message::<PyValueError>(py, stored.check_port(false).unwrap_err());
        assert!(text.starts_with("sc_certificate_storage "), "{text}");
    });
}
