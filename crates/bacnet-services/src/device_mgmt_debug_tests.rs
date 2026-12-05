//! The two password-carrying requests show whether a password is present
//! in their `Debug` output, never its text (#2915).

use super::*;

const SECRET: &str = "s3cret-Pa55";

#[test]
fn dcc_debug_masks_the_password() {
    let mut request = DeviceCommunicationControlRequest {
        time_duration: Some(5),
        enable_disable: EnableDisable::DISABLE_INITIATION,
        password: Some(SECRET.into()),
    };
    let shown = format!("{request:?}");
    assert!(shown.contains("password: Some(\"***\")"), "{shown}");
    assert!(shown.contains("time_duration: Some(5)"), "{shown}");
    for shown in [shown, format!("{request:#?}")] {
        assert!(!shown.contains(SECRET), "{shown}");
        assert!(shown.contains("\"***\""), "{shown}");
    }
    request.password = None;
    let shown = format!("{request:?}");
    assert!(shown.contains("password: None"), "{shown}");
}

#[test]
fn reinitialize_debug_masks_the_password() {
    let mut request = ReinitializeDeviceRequest {
        reinitialized_state: ReinitializedState::WARMSTART,
        password: Some(SECRET.into()),
    };
    let shown = format!("{request:?}");
    assert!(shown.contains("password: Some(\"***\")"), "{shown}");
    assert!(shown.contains("reinitialized_state"), "{shown}");
    for shown in [shown, format!("{request:#?}")] {
        assert!(!shown.contains(SECRET), "{shown}");
        assert!(shown.contains("\"***\""), "{shown}");
    }
    request.password = None;
    let shown = format!("{request:?}");
    assert!(shown.contains("password: None"), "{shown}");
}

/// A decoded request masks the password it carried just the same.
#[test]
fn a_decoded_request_masks_its_password() {
    let mut buf = BytesMut::new();
    ReinitializeDeviceRequest {
        reinitialized_state: ReinitializedState::COLDSTART,
        password: Some(SECRET.into()),
    }
    .encode(&mut buf)
    .unwrap();
    let decoded = ReinitializeDeviceRequest::decode(&buf).unwrap();
    assert_eq!(decoded.password.as_deref(), Some(SECRET));
    assert!(!format!("{decoded:?}").contains(SECRET));
}
