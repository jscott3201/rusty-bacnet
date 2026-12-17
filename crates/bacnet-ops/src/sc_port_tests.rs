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
