//! Refusals that stand behind others, on a BACnet/SC port's certificate
//! Files (#2852, design note §6.7 and §6.14): a port that lends a hub,
//! and the port's and the File's own checks.
use super::*;

/// §6.7: a port whose declaration lends a hub refuses every certificate
/// write, the owner's token included, and says so to whoever recognises
/// the write. Its Files read Read_Only FALSE all the same, as the standard
/// has them (Decision (maintainer, 2026-12-07): writable, refused by a
/// local rule), and its enable rows still take their writes.
#[test]
fn a_port_that_lends_a_hub_refuses_certificate_writes() {
    let mut site = site_with(Link::default(), true, true);
    let before = site.state();
    let new = certificate("bmV3");
    for (kind, instance) in [
        (Kind::OperationalCertificate, FILES[0]),
        (Kind::IssuerCertificate(1), FILES[1]),
        (Kind::IssuerCertificate(2), FILES[2]),
    ] {
        let target = site.db.sc_certificate_file_internal(&file(instance));
        let target = target.expect("a File of a port that takes changes");
        assert_eq!((target.port, target.kind), (port(), kind));
        assert!(target.hub_lent);
        // The port itself takes no token for it, whatever the File says.
        let (owner, held) = (site.owner().clone(), named(&site, instance));
        let token = ScPortChange::new_internal(&owner, port(), kind);
        let lender = site.db.builtin_sc_port(&port()).unwrap();
        assert!(
            lender
                .sc_certificate_change(token, &file(instance), held)
                .is_none()
        );
        assert_eq!(code(site.write(kind, instance, &new)), FILE_DENIED);
        assert_eq!(code(site.resize(kind, instance, 0)), WRITE_DENIED);
        let read_only = site.property(file(instance), P::READ_ONLY);
        assert_eq!(read_only, PropertyValue::Boolean(false));
    }
    assert_eq!(site.state(), before);
    // The request's File is the server's alone, here as anywhere.
    let read_only = site.property(file(FILES[3]), P::READ_ONLY);
    assert_eq!(read_only, PropertyValue::Boolean(true));

    let owner = site.owner().clone();
    let token = ScPortChange::new_internal(&owner, port(), Kind::DirectInitiate);
    let row = P::SC_DIRECT_CONNECT_INITIATE_ENABLE;
    let off = PropertyValue::Boolean(false);
    (site.db)
        .apply_sc_port_change_internal(token, &port(), row, &off, None)
        .unwrap();
}

/// Two refusals that stand behind others. A port gives no target, and
/// takes no token, for a File its rows do not name, even of the right
/// kind; and a File that reads Read_Only TRUE takes no write itself,
/// whoever calls it.
#[test]
fn a_port_and_a_file_each_refuse_on_their_own() {
    use crate::network_port::CertificateKind;
    let site = site();
    let owner = site.owner().clone();
    let held = site.db.builtin_sc_port(&port()).unwrap();
    let kind = CertificateKind::Operational;
    let token = || ScPortChange::new_internal(&owner, port(), Kind::OperationalCertificate);
    assert!(held.sc_certificate_target(&file(FILES[0]), kind).is_some());
    assert!(
        held.sc_certificate_change(token(), &file(FILES[0]), kind)
            .is_some()
    );
    for stranger in [FILES[1], 9] {
        assert!(held.sc_certificate_target(&file(stranger), kind).is_none());
        assert!(
            held.sc_certificate_change(token(), &file(stranger), kind)
                .is_none()
        );
    }

    let fixed = Link {
        fixed: true,
        ..Link::default()
    };
    let mut site = site_with(fixed, false, true);
    let before = site.state();
    let held = site.db.certificate_file_mut(&file(FILES[0])).unwrap();
    let stream = Write::Stream {
        start: Start::At(0),
        data: &certificate("bmV3"),
    };
    assert_eq!(code(held.write(stream)), FILE_DENIED);
    assert_eq!(code(held.write(Write::Size(0))), WRITE_DENIED);
    assert_eq!(site.state(), before);
}
