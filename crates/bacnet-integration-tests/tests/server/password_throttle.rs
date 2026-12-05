//! The throttle on wrong DeviceCommunicationControl and ReinitializeDevice
//! passwords (#2915), over loopback UDP: a source out of guesses gets the
//! wrong-password error for the right password too, on both services, and
//! another source is unaffected.

use super::*;
use bacnet_server::server::{
    DccOutcomeCounters, DccPolicy, PasswordFailureLimit, PasswordThrottle, ReinitOutcomeCounters,
};
use bacnet_types::enums::{EnableDisable, ErrorClass, ErrorCode, ReinitializedState};
use bacnet_types::error::{Error, RemoteError};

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
    let password = Some(password.to_owned());
    client
        .device_communication_control(to, EnableDisable::ENABLE, None, password)
        .await
}

async fn reinit(
    client: &BACnetClient<BipTransport>,
    to: &[u8],
    password: &str,
) -> Result<(), Error> {
    let password = Some(password.to_owned());
    client
        .reinitialize_device(to, ReinitializedState::WARMSTART, password)
        .await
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
    let mut guesser = make_client().await;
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
    let mut operator = make_client().await;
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
