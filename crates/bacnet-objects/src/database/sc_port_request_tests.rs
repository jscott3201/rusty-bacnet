//! The signing request File of a BACnet/SC port (#2852, design note §6.8):
//! what the server's start puts in it, what an activation that changes the
//! operational certificate does, and what it holds when no request could
//! be made.
use super::*;
use crate::network_port::{ScPortInForce, ScPortOrigin, ScPortSnapshot};

fn request(body: &str) -> Vec<u8> {
    block("CERTIFICATE REQUEST", body)
}

impl Site {
    /// The start's put in force, with `request` for the port's File.
    fn start(&mut self, request: &[u8]) -> Result<(), Error> {
        let owner = self.owner.clone().expect("SC ports held");
        let change = ScPortChange::new_internal(&owner, port(), Kind::Start);
        let pems = published();
        let set = ScPortSnapshot::new(
            ScPortOrigin::Changed,
            pems.operational.unwrap(),
            pems.issuers.map(Option::unwrap_or_default),
            ScPortOrigin::Changed,
            true,
            false,
        );
        let in_force = ScPortInForce {
            running: set,
            kept: None,
        };
        (self.db)
            .start_sc_port_internal(change, &in_force, request, None, None)
            .map(ScPortReconnect::run)
    }
}

/// The start's request is what the File serves, read-only; anything but
/// one request block refuses the start and leaves every File as it was.
#[test]
fn the_start_puts_the_request_in_its_file() {
    let mut site = site();
    site.start(&request("c3RhcnQ=")).unwrap();
    assert_eq!(site.data(FILES[3]), request("c3RhcnQ="));
    let read_only = site.property(file(FILES[3]), P::READ_ONLY);
    assert_eq!(read_only, PropertyValue::Boolean(true));

    let before = site.state();
    for bad in [
        certificate("bm90IGEgcmVxdWVzdA=="),
        block("PRIVATE KEY", "a2V5"),
    ] {
        assert!(site.start(&bad).is_err());
        assert_eq!(site.state(), before);
    }
}

/// An activation that changes the operational certificate serves the
/// request prepared with it; one that changes an issuer alone leaves the
/// File.
#[test]
fn an_activation_of_the_operational_certificate_renews_the_request() {
    let mut site = site();
    site.start(&request("c3RhcnQ=")).unwrap();
    *site.link.request.lock().unwrap() = Some(request("cmVuZXdlZA=="));

    let issuer = certificate("bmV3IGlzc3Vlcg==");
    site.write(Kind::IssuerCertificate(2), FILES[2], &issuer)
        .unwrap();
    let prepared = site.prepared();
    site.activate(prepared).unwrap();
    assert_eq!(site.data(FILES[3]), request("c3RhcnQ="), "an issuer alone");

    let operational = certificate("bmV3IG9wZXJhdGlvbmFsIGNlcnRpZmljYXRl");
    site.write(Kind::OperationalCertificate, FILES[0], &operational)
        .unwrap();
    assert_eq!(site.data(FILES[3]), request("c3RhcnQ="), "only waiting");
    let prepared = site.prepared();
    site.activate(prepared).unwrap();
    assert_eq!(site.data(FILES[3]), request("cmVuZXdlZA=="));
}

/// A request that could not be made, or is none, undoes no activation:
/// the certificate is in effect and the File keeps the earlier request.
#[test]
fn an_activation_stands_when_no_request_can_be_made() {
    for made in [None, Some(certificate("bm90IGEgcmVxdWVzdA=="))] {
        let mut site = site();
        site.start(&request("c3RhcnQ=")).unwrap();
        *site.link.request.lock().unwrap() = made;
        let operational = certificate("bmV3IG9wZXJhdGlvbmFsIGNlcnRpZmljYXRl");
        site.write(Kind::OperationalCertificate, FILES[0], &operational)
            .unwrap();
        let prepared = site.prepared();
        site.activate(prepared).unwrap();
        assert_eq!(site.in_effect(FILES[0]), operational);
        assert!(!site.pending());
        assert_eq!(site.data(FILES[3]), request("c3RhcnQ="));
    }
}

/// A refused activation leaves the request too.
#[test]
fn a_refused_activation_leaves_the_request() {
    let mut site = site();
    site.start(&request("c3RhcnQ=")).unwrap();
    *site.link.request.lock().unwrap() = Some(request("cmVuZXdlZA=="));
    let operational = certificate("bmV3IG9wZXJhdGlvbmFsIGNlcnRpZmljYXRl");
    site.write(Kind::OperationalCertificate, FILES[0], &operational)
        .unwrap();
    let prepared = site.prepared();
    site.link.refuse_swap.store(true, Ordering::SeqCst);
    assert!(site.activate(prepared).is_err());
    assert_eq!(site.data(FILES[3]), request("c3RhcnQ="));
}
