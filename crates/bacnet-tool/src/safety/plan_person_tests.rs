//! A write for a person only in the plan (#2973, #3117): the table's
//! strongest group says so by itself; a File's File_Size does when what
//! the desk read of the device's BACnet/SC ports raised it, at T3 with
//! that reason, and keeps the table's T3 otherwise. A re-read that raises
//! a write is another preview.

use bacnet_types::enums::ObjectType;
use bacnet_types::primitives::ObjectIdentifier;
use bytes::Bytes;

use super::*;
use crate::safety::certs;

/// File 5's File_Size of 0, as read before the write: 27 octets.
fn file_size(read: PreRead) -> Planned {
    let spec = WriteSpec {
        address: DeviceAddress::local(&[10, 0, 0, 100, 0xBA, 0xC0]).unwrap(),
        device: 100,
        object: ObjectIdentifier::new(ObjectType::FILE, 5).unwrap(),
        property: PropertyIdentifier::FILE_SIZE,
        index: None,
        value: Some("0".into()),
        priority: None,
    };
    let mut size = BytesMut::new();
    encode_property_value(&mut size, &PropertyValue::Unsigned(27)).unwrap();
    let read = PreRead {
        rows: vec![(
            PropertyIdentifier::FILE_SIZE,
            Ok(Bytes::from(size.to_vec())),
        )],
        ..read
    };
    let preview = preview(&[spec], &[read], |_, _, _| false, false, false).unwrap();
    preview.items.into_iter().next().unwrap()
}

#[test]
fn a_file_a_port_names_is_for_a_person_and_another_keeps_t3() {
    let plain = file_size(PreRead::default());
    assert_eq!(plain.gate, Gate::Allowed(Tier::T3));
    assert_eq!(plain.person_only, None);
    let table = tiers::reach(ObjectType::FILE, PropertyIdentifier::FILE_SIZE);
    assert_eq!(plain.why, table.why(), "the table's reason");

    for why in [certs::CERTIFICATE_FILE, certs::SILENT] {
        let raised = file_size(PreRead {
            person_only: Some(why),
            ..PreRead::default()
        });
        assert_eq!(raised.gate, Gate::Allowed(Tier::T3));
        assert_eq!(raised.person_only, Some(why));
        assert_eq!(raised.why, Some(why));
        let preview = Preview {
            address: raised.spec.address.clone(),
            device: 100,
            items: vec![plain.clone(), raised.clone()],
            batch: true,
            reverts: false,
            gate: Gate::Allowed(Tier::T3),
            why: None,
        };
        let (item, said) = preview.person_only().unwrap();
        assert_eq!((item, said), (&raised, why), "the raised write");
    }
}

/// The table's strongest group is for a person only with nothing read.
#[test]
fn the_strongest_group_says_so_by_itself() {
    let command = WriteSpec {
        object: ObjectIdentifier::new(ObjectType::COMMAND, 1).unwrap(),
        priority: None,
        value: Some("1".into()),
        ..file_size(PreRead::default()).spec
    };
    let command = WriteSpec {
        property: PropertyIdentifier::PRESENT_VALUE,
        ..command
    };
    let planned = preview(
        &[command],
        &[PreRead::default()],
        |_, _, _| false,
        false,
        false,
    )
    .unwrap()
    .items
    .remove(0);
    let table = tiers::reach(ObjectType::COMMAND, PropertyIdentifier::PRESENT_VALUE);
    assert!(planned.person_only.is_some());
    assert_eq!(planned.person_only, table.person_only());
}

/// A confirmed preview whose re-read raises a write to a person only is
/// stale: it isn't sent as confirmed.
#[test]
fn a_write_raised_since_its_preview_is_stale() {
    let confirmed = file_size(PreRead::default());
    let fresh = file_size(PreRead {
        person_only: Some(certs::CERTIFICATE_FILE),
        ..PreRead::default()
    });
    let one = |item: Planned| Preview {
        address: item.spec.address.clone(),
        device: 100,
        gate: item.gate.clone(),
        why: item.why,
        items: vec![item],
        batch: false,
        reverts: false,
    };
    assert!(one(confirmed.clone()).unchanged(&one(confirmed.clone())));
    assert!(!one(confirmed).unchanged(&one(fresh)));
}
