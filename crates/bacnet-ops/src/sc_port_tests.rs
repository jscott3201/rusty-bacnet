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
