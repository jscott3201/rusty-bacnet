//! Port_Filter on a router, as a server's start checks it and fills it in
//! (#3379, Clause 12.51.11).

use super::*;
use crate::database::ObjectDatabase;
use crate::database::test_wrapper::Plain;
use crate::host::{ForwarderPorts, check_forwarder_ports};
use crate::property_metadata::{PropertyConformance, PropertyMetadata, has_property};
use bacnet_types::enums::PropertyIdentifier as P;

fn ports(entries: &[(u8, bool)]) -> Vec<BACnetPortPermission> {
    entries
        .iter()
        .map(|&(port_id, enabled)| BACnetPortPermission { port_id, enabled })
        .collect()
}

fn id(instance: u32) -> ObjectIdentifier {
    ObjectIdentifier::new(ObjectType::NOTIFICATION_FORWARDER, instance).unwrap()
}

/// Forwarders 1, 2 and so on, with these filters.
fn database(filters: &[Option<&[(u8, bool)]>]) -> ObjectDatabase {
    let mut db = ObjectDatabase::new();
    for (instance, filter) in (1..).zip(filters) {
        let mut nf = NotificationForwarderObject::new(instance, format!("NF-{instance}")).unwrap();
        nf.set_port_filter(filter.map(ports));
        db.add(Box::new(nf)).unwrap();
    }
    db
}

fn held(db: &ObjectDatabase, instance: u32) -> Option<Vec<BACnetPortPermission>> {
    let nf = db.stored_as::<NotificationForwarderObject>(&id(instance));
    nf.unwrap().port_filter().map(<[_]>::to_vec)
}

/// The conformance of forwarder `instance`'s Port_Filter row, if it has one.
fn row(db: &ObjectDatabase, instance: u32) -> Option<PropertyConformance> {
    let nf = db.get(&id(instance)).unwrap();
    let rows = nf.property_metadata();
    let row: Option<&PropertyMetadata> = rows
        .iter()
        .find(|row| row.property_identifier == P::PORT_FILTER);
    row.map(|row| {
        assert!(row.write_capability.is_writable());
        row.conformance
    })
}

/// A filled row is required, and so is one the application configured; off a
/// router one stays optional, and none is made.
#[test]
fn a_start_on_a_router_fills_in_what_was_left_out() {
    let given: &[(u8, bool)] = &[(3, true), (1, false), (2, true)];
    let mut db = database(&[None, Some(given)]);
    db.check_forwarder_ports(3).unwrap();
    assert_eq!(held(&db, 1), None, "the check changes nothing");
    db.set_forwarder_ports(3);
    let all = ports(&[(1, true), (2, true), (3, true)]);
    assert_eq!(held(&db, 1), Some(all));
    assert_eq!(held(&db, 2), Some(ports(given)));
    for instance in [1, 2] {
        assert_eq!(row(&db, instance), Some(PropertyConformance::RequiredRead));
    }

    let mut db = database(&[None, Some(&[(0, true)])]);
    db.check_forwarder_ports(0).unwrap();
    db.set_forwarder_ports(0);
    assert_eq!(held(&db, 1), None);
    assert_eq!(row(&db, 1), None);
    assert_eq!(held(&db, 2), Some(ports(&[(0, true)])));
    assert_eq!(row(&db, 2), Some(PropertyConformance::Optional));
}

#[test]
fn a_list_that_does_not_name_each_port_once_is_refused() {
    for (given, taken) in [
        (&[(1, true), (2, false)][..], true),
        (&[(2, false), (1, false)], true),
        (&[], false),
        (&[(0, true)], false),
        (&[(1, true)], false),
        (&[(1, true), (1, true)], false),
        (&[(1, true), (3, true)], false),
        (&[(0, true), (1, true), (2, true)], false),
        (&[(1, true), (2, true), (2, true)], false),
    ] {
        let checked = database(&[None, Some(given)]).check_forwarder_ports(2);
        match checked {
            Ok(()) => assert!(taken, "{given:?}"),
            Err(error) => {
                assert!(!taken, "{given:?}");
                assert!(matches!(error, Error::InvalidConfig(_)));
                let text = error.to_string();
                assert!(text.contains("Notification Forwarder 2"), "{text}");
                assert!(text.contains("Port IDs 1 to 2"), "{text}");
            }
        }
    }
    // As many ports as a router can have.
    let every: Vec<_> = (1..=255).map(|id| (id, true)).collect();
    database(&[Some(&every)])
        .check_forwarder_ports(255)
        .unwrap();
    let mut db = database(&[None]);
    db.set_forwarder_ports(255);
    assert_eq!(held(&db, 1), Some(ports(&every)));
}

/// The same database started again: what a start filled in is the start's
/// to change, and a write to it stays while the ports do. What the
/// application set is checked each time.
#[test]
fn a_later_start_takes_back_only_what_a_start_filled_in() {
    let mut db = database(&[None]);
    db.set_forwarder_ports(2);
    let mut off = BytesMut::new();
    encode_port_permission(&mut off, &ports(&[(2, false)])[0]);
    db.get_mut(&id(1))
        .unwrap()
        .write_property(
            P::PORT_FILTER,
            Some(2),
            PropertyValue::ApplicationData(off.to_vec()),
            None,
        )
        .unwrap();
    db.check_forwarder_ports(2).unwrap();
    db.set_forwarder_ports(2);
    assert_eq!(held(&db, 1), Some(ports(&[(1, true), (2, false)])));

    // On a router with another port, and then on a link of its own.
    db.check_forwarder_ports(3).unwrap();
    db.set_forwarder_ports(3);
    let all = ports(&[(1, true), (2, true), (3, true)]);
    assert_eq!(held(&db, 1), Some(all));
    db.set_forwarder_ports(0);
    assert_eq!(held(&db, 1), None);
    let nf = db.get(&id(1)).unwrap();
    assert!(!has_property(&nf.property_metadata(), P::PORT_FILTER));

    let mut db = database(&[Some(&[(1, true), (2, true)])]);
    db.set_forwarder_ports(2);
    assert!(db.check_forwarder_ports(3).is_err());
    db.set_forwarder_ports(0);
    assert_eq!(held(&db, 1), Some(ports(&[(1, true), (2, true)])));
    assert_eq!(row(&db, 1), Some(PropertyConformance::Optional));
}

/// An application's own forwarder type, or an adapter around the built-in
/// one, is judged by the property it serves and never filled in.
#[test]
fn a_type_of_the_applications_own_is_checked_and_not_filled_in() {
    for (given, taken) in [
        (None, true),
        (Some(&[(2, true), (1, true)][..]), true),
        (Some(&[(0, true)][..]), false),
    ] {
        let mut nf = NotificationForwarderObject::new(1, "NF-1").unwrap();
        nf.set_port_filter(given.map(ports));
        let mut own: Box<dyn BACnetObject> = Box::new(nf);
        Plain::wrap(&mut own);
        let mut db = ObjectDatabase::new();
        db.add(own).unwrap();
        assert_eq!(db.check_forwarder_ports(2).is_ok(), taken, "{given:?}");
        db.set_forwarder_ports(2);
        let served = db.get(&id(1)).unwrap().read_property(P::PORT_FILTER, None);
        assert_eq!(served.is_ok(), given.is_some());
    }
}

/// A start that has no database yet asks object by object, and another
/// type's object always passes.
#[test]
fn one_object_is_checked_before_a_database_holds_it() {
    let mut nf = NotificationForwarderObject::new(4, "NF-4").unwrap();
    check_forwarder_ports(&nf, 2).unwrap();
    nf.set_port_filter(Some(ports(&[(0, true)])));
    check_forwarder_ports(&nf, 0).unwrap();
    let refused = check_forwarder_ports(&nf, 2).unwrap_err().to_string();
    assert!(refused.contains("Notification Forwarder 4"), "{refused}");
    let other = crate::analog::AnalogInputObject::new(
        4,
        "AI-4",
        bacnet_types::enums::EngineeringUnits::PERCENT,
    )
    .unwrap();
    check_forwarder_ports(&other, 2).unwrap();
}
