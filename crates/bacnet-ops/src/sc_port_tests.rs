//! The checks a BACnet/SC port's certificate gets before anything is sent
//! (#2852), and how the slots are named.

use super::*;

#[test]
fn slots_read_back_by_name() {
    for slot in CertificateSlot::ALL {
        assert_eq!(slot.name().parse::<CertificateSlot>().unwrap(), slot);
    }
    assert_eq!(
        " Issuer-2 ".parse::<CertificateSlot>().unwrap(),
        CertificateSlot::SecondIssuer
    );
    assert!("issuer".parse::<CertificateSlot>().is_err());
    assert_eq!(
        CertificateSlot::FirstIssuer.property(),
        (PropertyIdentifier::ISSUER_CERTIFICATE_FILES, Some(1))
    );
}

/// A port's rows as [`ScPortFiles::from_rows`] reads them (#3117): an
/// Abort that ended the read of Network_Type or of a certificate File's
/// property is never the device's answer, so it comes back as that Abort,
/// not as a port that names no File; the device's Error for one is its
/// answer, a port that names none.
#[test]
fn an_aborted_row_is_no_answer_from_the_port() {
    use bacnet_encoding::primitives::encode_property_value;
    use bacnet_types::enums::{AbortReason, ErrorClass, ErrorCode};
    use bytes::{Bytes, BytesMut};

    use crate::format::PropertyError;
    use PropertyIdentifier as P;

    let device = DeviceAddress::local(&[10, 0, 0, 2, 0xBA, 0xC0]).unwrap();
    let port = ObjectIdentifier::new(ObjectType::NETWORK_PORT, 2).unwrap();
    let file = |instance| {
        PropertyValue::ObjectIdentifier(ObjectIdentifier::new(ObjectType::FILE, instance).unwrap())
    };
    let value = |values: &[PropertyValue]| {
        let mut buf = BytesMut::new();
        for value in values {
            encode_property_value(&mut buf, value).unwrap();
        }
        Ok::<Bytes, PropertyError>(buf.freeze())
    };
    let rows = |broken: P, how: &PropertyError| {
        let sc = NetworkType::SECURE_CONNECT.to_raw();
        let mut rows = vec![
            (P::NETWORK_TYPE, value(&[PropertyValue::Enumerated(sc)])),
            (P::OPERATIONAL_CERTIFICATE_FILE, value(&[file(5)])),
            (P::ISSUER_CERTIFICATE_FILES, value(&[file(6), file(7)])),
        ];
        for row in &mut rows {
            if row.0 == broken {
                row.1 = Err(how.clone());
            }
        }
        rows
    };
    let read = |broken, how| ScPortFiles::from_rows(device.clone(), port, &rows(broken, &how));
    let abort = RemoteError::Abort {
        reason: AbortReason::OTHER,
    };
    for broken in [
        P::NETWORK_TYPE,
        P::OPERATIONAL_CERTIFICATE_FILE,
        P::ISSUER_CERTIFICATE_FILES,
    ] {
        match read(broken, PropertyError::Remote(abort)) {
            Err(OpsError::Refused { error, .. }) => assert_eq!(error, abort, "{broken}"),
            other => panic!("{broken}: {other:?}"),
        }
    }
    let unknown = PropertyError::Remote(RemoteError::Error {
        class: ErrorClass::PROPERTY,
        code: ErrorCode::UNKNOWN_PROPERTY,
    });
    for broken in [P::OPERATIONAL_CERTIFICATE_FILE, P::ISSUER_CERTIFICATE_FILES] {
        match read(broken, unknown.clone()) {
            Err(OpsError::ScPort(ScPortFault::NoCertificateFiles { property, .. })) => {
                assert_eq!(property, broken);
            }
            other => panic!("{broken}: {other:?}"),
        }
    }
    let whole = read(P::CHANGES_PENDING, PropertyError::Remote(abort)).unwrap();
    assert_eq!(whole.signing_request, None);
}

/// An Abort on one of the rows [`ScPortFiles::from_rows`] decides by wins
/// over the device's Error on another, whichever property it ended and in
/// whatever order the rows come: the read is unfinished, so the Error is
/// not the port's whole answer (#3117).
#[test]
fn an_abort_wins_over_an_error_on_another_row() {
    use bacnet_encoding::primitives::encode_property_value;
    use bacnet_types::enums::{AbortReason, ErrorClass, ErrorCode};
    use bytes::BytesMut;

    use crate::format::PropertyError;
    use PropertyIdentifier as P;

    let device = DeviceAddress::local(&[10, 0, 0, 2, 0xBA, 0xC0]).unwrap();
    let port = ObjectIdentifier::new(ObjectType::NETWORK_PORT, 2).unwrap();
    let mut sc = BytesMut::new();
    let kind = PropertyValue::Enumerated(NetworkType::SECURE_CONNECT.to_raw());
    encode_property_value(&mut sc, &kind).unwrap();
    let abort = RemoteError::Abort {
        reason: AbortReason::OUT_OF_RESOURCES,
    };
    let error = RemoteError::Error {
        class: ErrorClass::PROPERTY,
        code: ErrorCode::UNKNOWN_PROPERTY,
    };
    let decides = [
        P::NETWORK_TYPE,
        P::OPERATIONAL_CERTIFICATE_FILE,
        P::ISSUER_CERTIFICATE_FILES,
    ];
    for aborted in decides {
        for errored in decides.into_iter().filter(|p| *p != aborted) {
            let mut rows = vec![(P::NETWORK_TYPE, Ok(sc.clone().freeze()))];
            rows.retain(|(p, _)| *p != aborted && *p != errored);
            rows.push((errored, Err(PropertyError::Remote(error))));
            rows.push((aborted, Err(PropertyError::Remote(abort))));
            for order in [false, true] {
                if order {
                    rows.reverse();
                }
                match ScPortFiles::from_rows(device.clone(), port, &rows) {
                    Err(OpsError::Refused { error, .. }) => {
                        assert_eq!(error, abort, "{aborted} aborted, {errored} refused");
                    }
                    other => panic!("{aborted} aborted, {errored} refused: {other:?}"),
                }
            }
        }
    }
}
