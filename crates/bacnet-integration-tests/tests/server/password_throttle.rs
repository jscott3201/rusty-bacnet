//! The throttle on wrong DeviceCommunicationControl and ReinitializeDevice
//! passwords (#2915), over loopback UDP: a source out of guesses gets the
//! wrong-password error for the right password too, on both services, and
//! another source is unaffected. A DCC request that local policy refuses
//! whatever its password (DenyAll, a source the restriction excludes), and
//! a ReinitializeDevice to a server with no handler or for an undefined
//! state, is denied before the password is compared, and spends nothing
//! (#2938).

use super::*;
use bacnet_server::server::{
    DccOutcomeCounters, DccPolicy, DccSource, DccSourceRestriction, PasswordFailureLimit,
    PasswordThrottle, ReinitOutcomeCounters,
};
use bacnet_types::enums::{EnableDisable, ErrorClass, ErrorCode, ReinitializedState};
use bacnet_types::error::{Error, RemoteError};
use std::sync::atomic::{AtomicUsize, Ordering};

const RIGHT: &str = "lab-pass";

/// A server guarding both services with `RIGHT`, two guesses per source.
async fn guarded_server() -> BACnetServer<BipTransport> {
    BACnetServer::bip_builder()
        .interface(Ipv4Addr::LOCALHOST)
        .port(0)
        .broadcast_address(Ipv4Addr::LOCALHOST)
        .device(bacnet_objects::DeviceIdentity::new(1234, 555).unwrap())
        .dcc_policy(DccPolicy::RequirePassword)
        .dcc_password(RIGHT)
        .reinit_password(RIGHT)
        .on_reinitialize(|_, _| Ok(()))
        .password_throttle(PasswordThrottle {
            per_source: PasswordFailureLimit {
                capacity: 2,
                refill_interval_ms: 3_600_000,
            },
            ..PasswordThrottle::default()
        })
        .build()
        .await
        .unwrap()
}

async fn dcc(client: &BACnetClient<BipTransport>, to: &[u8], password: &str) -> Result<(), Error> {
    dcc_with(client, to, EnableDisable::ENABLE, Some(password)).await
}

async fn dcc_with(
    client: &BACnetClient<BipTransport>,
    to: &[u8],
    mode: EnableDisable,
    password: Option<&str>,
) -> Result<(), Error> {
    let password = password.map(str::to_owned);
    client
        .device_communication_control(to, mode, None, password)
        .await
}

/// One token per source and one for the server, none back within a test:
/// a single charge anywhere shows.
fn one_guess() -> PasswordThrottle {
    let one = PasswordFailureLimit {
        capacity: 1,
        refill_interval_ms: 3_600_000,
    };
    PasswordThrottle {
        per_source: one,
        global: one,
        ..PasswordThrottle::default()
    }
}

fn is_denied(result: &Result<(), Error>) -> bool {
    matches!(
        result,
        Err(Error::Remote(RemoteError::Error { class, code }))
            if *class == ErrorClass::SERVICES && *code == ErrorCode::SERVICE_REQUEST_DENIED
    )
}

/// Every DCC mode, with no password, a wrong one and the right one: twelve
/// requests, each refused by local policy before its password is compared.
async fn all_denied(client: &BACnetClient<BipTransport>, to: &[u8]) -> u64 {
    let mut sent = 0;
    for round in 0..2 {
        for mode in [EnableDisable::ENABLE, EnableDisable::DISABLE_INITIATION] {
            for password in [None, Some("guess"), Some(RIGHT)] {
                let result = dcc_with(client, to, mode, password).await;
                assert!(
                    is_denied(&result),
                    "{round} {mode:?} {password:?}: {result:?}"
                );
                sent += 1;
            }
        }
    }
    sent
}

async fn reinit(
    client: &BACnetClient<BipTransport>,
    to: &[u8],
    password: &str,
) -> Result<(), Error> {
    reinit_with(client, to, ReinitializedState::WARMSTART, Some(password)).await
}

async fn reinit_with(
    client: &BACnetClient<BipTransport>,
    to: &[u8],
    state: ReinitializedState,
    password: Option<&str>,
) -> Result<(), Error> {
    let password = password.map(str::to_owned);
    client.reinitialize_device(to, state, password).await
}

fn is_password_failure(result: &Result<(), Error>) -> bool {
    matches!(
        result,
        Err(Error::Remote(RemoteError::Error { class, code }))
            if *class == ErrorClass::SECURITY && *code == ErrorCode::PASSWORD_FAILURE
    )
}

#[tokio::test]
async fn a_source_out_of_guesses_is_refused_the_right_password_on_both_services() {
    let mut server = guarded_server().await;
    let server_mac = server.local_mac().to_vec();
    let guesser = make_client().await;
    // One wrong guess on each service spends the source's two.
    let first = dcc(&guesser, &server_mac, "guess-1").await;
    assert!(is_password_failure(&first), "{first:?}");
    let second = reinit(&guesser, &server_mac, "guess-2").await;
    assert!(is_password_failure(&second), "{second:?}");
    // The right password now gets the same error, on either service.
    let refused = dcc(&guesser, &server_mac, RIGHT).await;
    assert!(is_password_failure(&refused), "{refused:?}");
    let refused = reinit(&guesser, &server_mac, RIGHT).await;
    assert!(is_password_failure(&refused), "{refused:?}");

    // Another source, the same server: unaffected.
    let operator = make_client().await;
    dcc(&operator, &server_mac, RIGHT).await.unwrap();
    reinit(&operator, &server_mac, RIGHT).await.unwrap();

    assert_eq!(
        server.dcc_outcome_counters(),
        DccOutcomeCounters {
            accepted_total: 1,
            password_failure_total: 1,
            throttled_total: 1,
            ..DccOutcomeCounters::default()
        }
    );
    assert_eq!(
        server.reinit_outcome_counters(),
        ReinitOutcomeCounters {
            password_failure_total: 1,
            throttled_total: 1,
        }
    );

    guesser.stop().await.unwrap();
    operator.stop().await.unwrap();
    server.stop().await.unwrap();
}

/// A host the source restriction excludes is denied whatever its password,
/// and its requests spend nothing from the throttle: its own bucket and the
/// server's single token are still there afterwards (#2938).
#[tokio::test]
async fn an_excluded_host_is_denied_before_its_password_and_spends_nothing() {
    let operator = make_client().await;
    let allowed = DccSource::Direct(operator.local_mac().to_vec());
    let mut server = BACnetServer::bip_builder()
        .interface(Ipv4Addr::LOCALHOST)
        .port(0)
        .broadcast_address(Ipv4Addr::LOCALHOST)
        .device(bacnet_objects::DeviceIdentity::new(1234, 555).unwrap())
        .dcc_policy(DccPolicy::RequirePassword)
        .dcc_password(RIGHT)
        .dcc_source_restriction(Some(DccSourceRestriction::new(vec![allowed]).unwrap()))
        .reinit_password(RIGHT)
        .on_reinitialize(|_, _| Ok(()))
        .password_throttle(one_guess())
        .build()
        .await
        .unwrap();
    let server_mac = server.local_mac().to_vec();
    let excluded = make_client().await;

    let denied = all_denied(&excluded, &server_mac).await;
    // Nothing was spent: the excluded host's one token is there for a
    // ReinitializeDevice, which has no source restriction, and the server's
    // one token is still there for the operator.
    reinit(&excluded, &server_mac, RIGHT).await.unwrap();
    dcc(&operator, &server_mac, RIGHT).await.unwrap();
    assert_eq!(
        server.dcc_outcome_counters(),
        DccOutcomeCounters {
            accepted_total: 1,
            policy_denied_total: denied,
            ..DccOutcomeCounters::default()
        }
    );

    // The throttle is live with these settings: one wrong Reinit password
    // spends the server's token, and the operator is throttled.
    let wrong = reinit(&excluded, &server_mac, "guess").await;
    assert!(is_password_failure(&wrong), "{wrong:?}");
    let throttled = dcc(&operator, &server_mac, RIGHT).await;
    assert!(is_password_failure(&throttled), "{throttled:?}");
    assert_eq!(server.dcc_outcome_counters().throttled_total, 1);
    assert_eq!(server.dcc_outcome_counters().password_failure_total, 0);

    excluded.stop().await.unwrap();
    operator.stop().await.unwrap();
    server.stop().await.unwrap();
}

/// DenyAll answers SERVICE_REQUEST_DENIED whatever the password, which it
/// never compares, so nothing is spent from the throttle (#2938).
#[tokio::test]
async fn deny_all_is_denied_whatever_the_password_and_spends_nothing() {
    let mut server = BACnetServer::bip_builder()
        .interface(Ipv4Addr::LOCALHOST)
        .port(0)
        .broadcast_address(Ipv4Addr::LOCALHOST)
        .device(bacnet_objects::DeviceIdentity::new(1234, 555).unwrap())
        .dcc_policy(DccPolicy::DenyAll)
        .dcc_password(RIGHT)
        .reinit_password(RIGHT)
        .on_reinitialize(|_, _| Ok(()))
        .password_throttle(one_guess())
        .build()
        .await
        .unwrap();
    let server_mac = server.local_mac().to_vec();
    let client = make_client().await;

    let denied = all_denied(&client, &server_mac).await;
    assert_eq!(
        server.dcc_outcome_counters(),
        DccOutcomeCounters {
            policy_denied_total: denied,
            ..DccOutcomeCounters::default()
        }
    );
    // The source's one token and the server's are both still there.
    reinit(&client, &server_mac, RIGHT).await.unwrap();
    assert_eq!(
        server.reinit_outcome_counters(),
        ReinitOutcomeCounters::default()
    );

    client.stop().await.unwrap();
    server.stop().await.unwrap();
}

/// With no `on_reinitialize` handler every ReinitializeDevice is refused
/// before any password is looked at: a missing password and any given one
/// get SERVICE_REQUEST_DENIED, and nothing is spent from the throttle the
/// server shares with DCC (#2938). Such a server has no ReinitializeDevice
/// password to give: the build refuses one without a handler (#2617).
#[tokio::test]
async fn a_reinit_without_a_handler_is_denied_before_its_password_and_spends_nothing() {
    let mut server = BACnetServer::bip_builder()
        .interface(Ipv4Addr::LOCALHOST)
        .port(0)
        .broadcast_address(Ipv4Addr::LOCALHOST)
        .device(bacnet_objects::DeviceIdentity::new(1234, 555).unwrap())
        .dcc_policy(DccPolicy::RequirePassword)
        .dcc_password(RIGHT)
        .password_throttle(one_guess())
        .build()
        .await
        .unwrap();
    let server_mac = server.local_mac().to_vec();
    let client = make_client().await;

    for state in [
        ReinitializedState::WARMSTART,
        ReinitializedState::COLDSTART,
        ReinitializedState::START_BACKUP,
        ReinitializedState::ACTIVATE_CHANGES,
    ] {
        for password in [None, Some("guess"), Some(RIGHT)] {
            let result = reinit_with(&client, &server_mac, state, password).await;
            assert!(is_denied(&result), "{state:?} {password:?}: {result:?}");
        }
    }
    assert_eq!(
        server.reinit_outcome_counters(),
        ReinitOutcomeCounters::default()
    );
    // The source's one token and the server's are both still there.
    dcc(&client, &server_mac, RIGHT).await.unwrap();
    // The DCC password is still checked, and spends the tokens.
    let wrong = dcc(&client, &server_mac, "guess").await;
    assert!(is_password_failure(&wrong), "{wrong:?}");
    assert_eq!(
        server.dcc_outcome_counters(),
        DccOutcomeCounters {
            accepted_total: 1,
            password_failure_total: 1,
            ..DccOutcomeCounters::default()
        }
    );

    client.stop().await.unwrap();
    server.stop().await.unwrap();
}

/// An undefined ReinitializeDevice state is refused whatever its password,
/// so with a handler installed too it is refused before the password is
/// compared: a wrong, missing and right password all get
/// SERVICE_REQUEST_DENIED, the handler never runs, and nothing is spent
/// from the throttle (#2938).
#[tokio::test]
async fn an_undefined_reinit_state_is_denied_before_its_password_and_spends_nothing() {
    let handled = Arc::new(AtomicUsize::new(0));
    let counted = handled.clone();
    let mut server = BACnetServer::bip_builder()
        .interface(Ipv4Addr::LOCALHOST)
        .port(0)
        .broadcast_address(Ipv4Addr::LOCALHOST)
        .device(bacnet_objects::DeviceIdentity::new(1234, 555).unwrap())
        .dcc_policy(DccPolicy::RequirePassword)
        .dcc_password(RIGHT)
        .reinit_password(RIGHT)
        .on_reinitialize(move |_, _| {
            counted.fetch_add(1, Ordering::SeqCst);
            Ok(())
        })
        .password_throttle(one_guess())
        .build()
        .await
        .unwrap();
    let server_mac = server.local_mac().to_vec();
    let client = make_client().await;

    for raw in [8, u32::MAX] {
        let state = ReinitializedState::from_raw(raw);
        for password in [None, Some("guess"), Some(RIGHT)] {
            let result = reinit_with(&client, &server_mac, state, password).await;
            assert!(is_denied(&result), "{raw} {password:?}: {result:?}");
        }
    }
    assert_eq!(handled.load(Ordering::SeqCst), 0);
    assert_eq!(
        server.reinit_outcome_counters(),
        ReinitOutcomeCounters::default()
    );
    // The source's one token and the server's are both still there.
    dcc(&client, &server_mac, RIGHT).await.unwrap();
    // A defined state with a wrong password is still checked, and spends.
    let wrong = reinit(&client, &server_mac, "guess").await;
    assert!(is_password_failure(&wrong), "{wrong:?}");
    assert_eq!(handled.load(Ordering::SeqCst), 0);

    client.stop().await.unwrap();
    server.stop().await.unwrap();
}
