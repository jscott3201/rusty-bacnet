//! [`Device::read_many`](crate::Device::read_many) of array elements from a
//! device whose answers leave some out, or send them in another order or
//! without their indexes (#3158): each reading is its own element's or has
//! no value, at the cost of the one request. And what
//! [`rpm_rows`](crate::raw::rpm_rows) makes of an element with an index.

use bacnet_encoding::primitives::encode_property_value;
use bacnet_services::rpm::{
    ReadAccessResult, ReadPropertyMultipleACK, ReadPropertyMultipleRequest, ReadResultElement,
};
use bacnet_transport::loopback::LoopbackTransport;
use bacnet_transport::test_transport::TestTransport;
use bacnet_types::enums::{ObjectType, PropertyIdentifier};
use bacnet_types::primitives::PropertyValue;
use bytes::{Bytes, BytesMut};

use super::read::rpm_rows;
use super::read_many_tests::{Script, rpms, rps, scripted};
use super::tests::{lab_at, lab_device, lab_on, oid, stop};
use super::*;
use crate::format::PropertyError;
use crate::reading::PropertyRef;

/// The size of the array the device answers with.
const SIZE: u32 = 16;

/// The device's value for element `index` of any array property: the
/// element's number, or the whole array of them.
fn element(index: Option<u32>) -> Bytes {
    let mut value = BytesMut::new();
    for number in index.map_or(1..=SIZE, |index| index..=index) {
        encode_property_value(&mut value, &PropertyValue::Real(number as f32)).unwrap();
    }
    value.freeze()
}

/// The device's answer to the RPM request `data`: every reference answered
/// with its [`element`] in the order asked, then changed by `alter`.
fn answered(data: &[u8], alter: fn(&mut Vec<ReadAccessResult>)) -> Script {
    let request = ReadPropertyMultipleRequest::decode(data).expect("an RPM request");
    let mut results: Vec<ReadAccessResult> = request
        .list_of_read_access_specs
        .into_iter()
        .map(|spec| ReadAccessResult {
            object_identifier: spec.object_identifier,
            list_of_results: spec
                .list_of_property_references
                .into_iter()
                .map(|reference| ReadResultElement {
                    property_identifier: reference.property_identifier,
                    property_array_index: reference.property_array_index,
                    property_value: Some(element(reference.property_array_index)),
                    error: None,
                })
                .collect(),
        })
        .collect();
    alter(&mut results);
    let mut ack = BytesMut::new();
    ReadPropertyMultipleACK {
        list_of_read_access_results: results,
    }
    .encode(&mut ack)
    .unwrap();
    Script::Ack(ack.to_vec())
}

/// The octets each of `wanted` reads as from the lab device behind `link`.
/// The odd answer costs no other request, and the device isn't taken as
/// refusing RPM.
async fn read(
    link: fn(LoopbackTransport) -> TestTransport,
    wanted: &[&str],
) -> Vec<Result<Bytes, PropertyError>> {
    let (client, server) = lab_on(link).await;
    let device = lab_device(&client).await;
    let read = device.read_many(wanted.iter().copied()).await.unwrap();
    assert!(read.stopped.is_none(), "{read:?}");
    assert_eq!(read.via, Some(ReadVia::Rpm));
    let transport = client.low_level().transport();
    assert_eq!((rpms(transport), rps(transport)), (1, 0), "one request");
    assert!(!client.refused_rpm(&lab_at()));
    assert_eq!(read.readings.len(), wanted.len());
    for (reading, text) in read.readings.iter().zip(wanted) {
        let asked: PropertyRef = text.parse().unwrap();
        assert_eq!(
            (reading.object, reading.property, reading.index),
            (asked.object, asked.property, asked.index),
            "a reading each, in the order asked for"
        );
    }
    let values = read
        .readings
        .into_iter()
        .map(|reading| reading.value.map(|value| Bytes::from(value.raw)))
        .collect();
    drop(device);
    stop(client, server).await;
    values
}

/// Elements 8 and 9 of one array, in one access specification.
const TOGETHER: [&str; 2] = ["ao:1 priority-array[8]", "ao:1 priority-array[9]"];

/// The same with another object between them, so in two.
const APART: [&str; 3] = [
    "ao:1 priority-array[8]",
    "ai:1 pv",
    "ao:1 priority-array[9]",
];

const NO_VALUE: Result<Bytes, PropertyError> = Err(PropertyError::NoValue);

#[tokio::test(start_paused = true)]
async fn an_element_left_out_reads_as_no_value() {
    let link = |inner| {
        scripted(inner, |_, _, data| {
            answered(data, |results| drop(results[0].list_of_results.remove(0)))
        })
    };
    let read = read(link, &TOGETHER).await;
    assert_eq!(read, [NO_VALUE, Ok(element(Some(9)))]);
}

#[tokio::test(start_paused = true)]
async fn two_elements_in_the_other_order_read_as_their_own() {
    let link = |inner| {
        scripted(inner, |_, _, data| {
            answered(data, |results| results[0].list_of_results.reverse())
        })
    };
    let read = read(link, &TOGETHER).await;
    assert_eq!(read, [Ok(element(Some(8))), Ok(element(Some(9)))]);
}

#[tokio::test(start_paused = true)]
async fn an_element_s_result_left_out_reads_as_no_value() {
    let link = |inner| {
        scripted(inner, |_, _, data| {
            answered(data, |results| drop(results.remove(0)))
        })
    };
    let read = read(link, &APART).await;
    let other = Ok(element(None));
    assert_eq!(read, [NO_VALUE, other, Ok(element(Some(9)))]);
}

#[tokio::test(start_paused = true)]
async fn two_elements_results_in_the_other_order_read_as_their_own() {
    let link = |inner| {
        scripted(inner, |_, _, data| {
            answered(data, |results| results.swap(0, 2))
        })
    };
    let read = read(link, &APART).await;
    let other = Ok(element(None));
    assert_eq!(read, [Ok(element(Some(8))), other, Ok(element(Some(9)))]);
}

#[tokio::test(start_paused = true)]
async fn an_element_and_the_whole_array_in_the_other_order_read_as_their_own() {
    let link = |inner| {
        scripted(inner, |_, _, data| {
            answered(data, |results| results[0].list_of_results.reverse())
        })
    };
    let read = read(link, &["ao:1 priority-array[3]", "ao:1 priority-array"]).await;
    assert_eq!(read, [Ok(element(Some(3))), Ok(element(None))]);
}

/// A device that leaves the indexes out: one element asked for alone has
/// its value; of two, each is one of several and has none, and neither is
/// asked for again.
#[tokio::test(start_paused = true)]
async fn elements_without_their_indexes_read_only_when_alone() {
    let link = |inner| {
        scripted(inner, |_, _, data| {
            answered(data, |results| {
                for element in results.iter_mut().flat_map(|r| &mut r.list_of_results) {
                    element.property_array_index = None;
                }
            })
        })
    };
    assert_eq!(read(link, &TOGETHER).await, [NO_VALUE, NO_VALUE]);
    assert_eq!(read(link, &APART).await[0], NO_VALUE);
    assert_eq!(read(link, &TOGETHER[..1]).await, [Ok(element(Some(8)))]);
}

/// Rows say nothing of an index, and every caller of `rpm_rows` asks for
/// whole properties: an element with an index is no answer to it.
#[test]
fn an_element_with_an_index_is_no_row() {
    let sent = |property, index| ReadResultElement {
        property_identifier: property,
        property_array_index: index,
        property_value: Some(element(index)),
        error: None,
    };
    let (array, name) = (
        PropertyIdentifier::PRIORITY_ARRAY,
        PropertyIdentifier::OBJECT_NAME,
    );
    let ack = |list_of_results| ReadPropertyMultipleACK {
        list_of_read_access_results: vec![ReadAccessResult {
            object_identifier: oid(ObjectType::ANALOG_OUTPUT, 1),
            list_of_results,
        }],
    };
    let rows = rpm_rows(ack(vec![
        sent(array, Some(3)),
        sent(array, None),
        sent(name, None),
    ]));
    assert_eq!(
        rows,
        [(array, Ok(element(None))), (name, Ok(element(None)))]
    );
    assert!(rpm_rows(ack(vec![sent(array, Some(3))])).is_empty());
}
