//! The policy a Python server installs stays on Tokio's blocking pool
//! (#2049): a Python callable may block, so it is never asked inline. The
//! read-only stance, which runs no Python, is pinned beside the shared
//! server-keyword parser (`server/settings_tests.rs`).
use super::*;
use bacnet_server::ServerPolicy;

fn callback() -> MutationSetting {
    Python::initialize();
    Python::attach(|py| {
        let callable = py.eval(c"lambda context: True", None, None).unwrap();
        MutationSetting {
            callback: Some(Arc::new(PolicyCallable {
                callable: callable.unbind(),
                keyword: "mutation_policy",
            })),
            ..MutationSetting::default()
        }
    })
}

#[test]
fn a_python_servers_policy_is_never_asked_inline() {
    for audit_allow_all in [false, true] {
        let policy = server_policy(audit_allow_all, &callback(), None).unwrap();
        assert!(policy.decides_mutations());
        assert!(
            !policy.decides_inline(),
            "audit_allow_all: {audit_allow_all}"
        );
    }
    let audit_only = server_policy(true, &MutationSetting::default(), None).unwrap();
    assert!(!audit_only.decides_mutations());
    assert!(!audit_only.decides_inline());
    assert!(server_policy(false, &MutationSetting::default(), None).is_none());
}
