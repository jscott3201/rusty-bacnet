//! Which batches name one target twice ([`repeated_target`]).

use bacnet_types::primitives::ObjectIdentifier;

use super::*;

/// MSV:1's State_Text, element `index` (none: the whole array).
fn state_text(index: Option<u32>) -> WriteSpec {
    WriteSpec {
        address: DeviceAddress::local(&[10, 0, 0, 100, 0xBA, 0xC0]).unwrap(),
        device: 100,
        object: ObjectIdentifier::new(ObjectType::MULTI_STATE_VALUE, 1).unwrap(),
        property: PropertyIdentifier::STATE_TEXT,
        index,
        value: Some("\"A\"".into()),
        priority: None,
    }
}

/// Why `specs` as a batch is refused, if it is.
fn refused(specs: &[WriteSpec]) -> Option<String> {
    repeated_target(&specs.iter().collect::<Vec<_>>())
}

/// An element and the whole of its array in one batch are refused, in
/// either order and with other writes between, before anything is sent
/// (#2988): one ledger entry would take both before the device answered
/// either. Two elements, or one array's element beside another
/// property's whole, are a batch.
#[test]
fn a_batch_may_not_write_an_element_and_its_whole_array() {
    let element = state_text(Some(2));
    let whole = state_text(None);
    let mut other = state_text(None);
    other.property = PropertyIdentifier::DESCRIPTION;
    let how = "multi-state-value 1 state-text appears as an element and as the whole array";
    for batch in [
        vec![element.clone(), whole.clone()],
        vec![whole.clone(), element.clone()],
        vec![element.clone(), other.clone(), whole.clone()],
        vec![state_text(Some(1)), element.clone(), whole.clone()],
    ] {
        let why = refused(&batch).expect("refused");
        assert!(why.contains(how), "{why}");
        assert!(why.ends_with("write them one at a time"), "{why}");
    }
    assert_eq!(refused(&[state_text(Some(1)), element.clone()]), None);
    assert_eq!(refused(&[element.clone(), other]), None);
    let mut elsewhere = whole;
    elsewhere.object = ObjectIdentifier::new(ObjectType::MULTI_STATE_VALUE, 2).unwrap();
    assert_eq!(refused(&[element.clone(), elsewhere]), None);

    // A repeat after a different element is still a repeat.
    let repeat = [state_text(Some(1)), element.clone(), element];
    let why = refused(&repeat).expect("refused");
    assert!(why.ends_with("state-text appears twice"), "{why}");
}
