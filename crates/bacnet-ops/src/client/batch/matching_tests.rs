//! The matching of a batch's references with an answer's elements (#3158):
//! each line of the issue's table of cases, the rows of the Device object's
//! wildcard instance beside those naming an instance, and which rows are
//! missing.

use bacnet_encoding::primitives::encode_property_value;
use bacnet_services::rpm::ReadResultElement;
use bacnet_types::enums::{ErrorClass, ErrorCode};
use bacnet_types::error::RemoteError;
use bytes::BytesMut;

use super::*;
use crate::client::batch::Cut;

/// The array property the cases read.
const P: PropertyIdentifier = PropertyIdentifier::PRIORITY_ARRAY;
const ID: PropertyIdentifier = PropertyIdentifier::OBJECT_IDENTIFIER;
const NAME: PropertyIdentifier = PropertyIdentifier::OBJECT_NAME;

const WHOLE: Option<u32> = None;
const NO_VALUE: Held = Err(PropertyError::NoValue);

/// A reference: its property and index.
type Asked = (PropertyIdentifier, Option<u32>);

/// An element as a device sends it: its property, its index, what it holds.
type Sent = (PropertyIdentifier, Option<u32>, Held);

fn encoded(values: &[PropertyValue]) -> Bytes {
    let mut buf = BytesMut::new();
    for value in values {
        encode_property_value(&mut buf, value).unwrap();
    }
    buf.freeze()
}

/// A single value, a REAL.
fn one(value: f32) -> Held {
    Ok(encoded(&[PropertyValue::Real(value)]))
}

fn unsigned(value: u64) -> Held {
    Ok(encoded(&[PropertyValue::Unsigned(value)]))
}

/// A whole array of three.
fn array() -> Held {
    Ok(encoded(&[1.0, 2.0, 3.0].map(PropertyValue::Real)))
}

fn refused(code: ErrorCode) -> PropertyError {
    let class = ErrorClass::PROPERTY;
    PropertyError::Remote(RemoteError::Error { class, code })
}

/// The device's error for an index of a property that is no array.
fn no_array() -> Held {
    Err(refused(ErrorCode::PROPERTY_IS_NOT_AN_ARRAY))
}

fn output(instance: u32) -> ObjectIdentifier {
    ObjectIdentifier::new(ObjectType::ANALOG_OUTPUT, instance).unwrap()
}

fn device(instance: u32) -> ObjectIdentifier {
    ObjectIdentifier::new(ObjectType::DEVICE, instance).unwrap()
}

fn wildcard() -> ObjectIdentifier {
    device(ObjectIdentifier::WILDCARD_INSTANCE)
}

/// A batch row reading `wanted` of `object`, its key its place.
fn rows(asked: &[(ObjectIdentifier, &[Asked])]) -> Vec<BatchRow<usize>> {
    let row = |(key, (object, wanted)): (usize, &(ObjectIdentifier, &[_]))| BatchRow {
        key,
        object: *object,
        wanted: wanted.to_vec(),
        one_by_one: wanted.len(),
        origin: None,
        cut: Cut::No,
    };
    asked.iter().enumerate().map(row).collect()
}

fn result(object: ObjectIdentifier, sent: &[Sent]) -> ReadAccessResult {
    let element = |(property, index, holds): &Sent| ReadResultElement {
        property_identifier: *property,
        property_array_index: *index,
        property_value: holds.clone().ok(),
        error: match holds {
            Err(PropertyError::Remote(RemoteError::Error { class, code })) => Some((*class, *code)),
            _ => None,
        },
    };
    ReadAccessResult {
        object_identifier: object,
        list_of_results: sent.iter().map(element).collect(),
    }
}

/// What the references to [`P`] of one object by the indexes `asked` each
/// read of an answer with the elements `sent`: the same whether they went
/// in one access specification or one each, and whether the answer has the
/// elements in one result or one each.
fn read(asked: &[Option<u32>], sent: &[(Option<u32>, Held)]) -> Vec<Held> {
    let wanted: Vec<_> = asked.iter().map(|&index| (P, index)).collect();
    let sent: Vec<Sent> = sent.iter().map(|(i, held)| (P, *i, held.clone())).collect();
    let ao = output(1);
    let batches = [
        rows(&[(ao, &wanted[..])]),
        rows(&wanted.chunks(1).map(|one| (ao, one)).collect::<Vec<_>>()),
    ];
    let answers = [
        vec![result(ao, &sent)],
        sent.chunks(1).map(|one| result(ao, one)).collect(),
    ];
    let mut reads = Vec::new();
    for batch in &batches {
        for answer in &answers {
            let mut read = Vec::new();
            for (row, (key, entries)) in batch.iter().zip(matched(None, batch, answer.clone()).1) {
                assert_eq!(key, row.key);
                match entries {
                    Ok(entries) => {
                        assert_eq!(entries.len(), row.wanted.len(), "an entry a reference");
                        assert!(entries.iter().all(|(property, _)| *property == P));
                        read.extend(entries.into_iter().map(|(_, value)| value));
                    }
                    Err(Missing) => read.extend(row.wanted.iter().map(|_| NO_VALUE)),
                }
            }
            reads.push(read);
        }
    }
    let first = reads.remove(0);
    assert!(
        reads.iter().all(|read| *read == first),
        "{first:?} {reads:?}"
    );
    first
}

#[test]
fn an_element_left_out_has_no_value_and_the_other_its_own() {
    let read = read(&[Some(8), Some(9)], &[(Some(9), one(9.0))]);
    assert_eq!(read, [NO_VALUE, one(9.0)]);
}

#[test]
fn elements_in_another_order_are_each_their_own() {
    let sent = [(Some(9), one(9.0)), (Some(8), one(8.0))];
    assert_eq!(read(&[Some(8), Some(9)], &sent), [one(8.0), one(9.0)]);
}

#[test]
fn an_element_and_the_whole_array_in_another_order_are_each_their_own() {
    let sent = [(WHOLE, array()), (Some(3), one(3.0))];
    assert_eq!(read(&[Some(3), WHOLE], &sent), [one(3.0), array()]);
}

#[test]
fn an_element_asked_for_twice_and_sent_once_goes_to_the_first() {
    let read = read(&[Some(8), Some(8)], &[(Some(8), one(8.0))]);
    assert_eq!(read, [one(8.0), NO_VALUE]);
}

#[test]
fn an_element_sent_twice_gives_the_first() {
    let sent = [(Some(8), one(8.0)), (Some(8), one(80.0))];
    assert_eq!(read(&[Some(8)], &sent), [one(8.0)]);
}

#[test]
fn another_element_is_no_value() {
    assert_eq!(read(&[Some(8)], &[(Some(9), one(9.0))]), [NO_VALUE]);
}

#[test]
fn an_element_is_not_the_whole_property() {
    assert_eq!(read(&[WHOLE], &[(Some(3), one(3.0))]), [NO_VALUE]);
}

#[test]
fn one_single_value_without_an_index_is_the_one_element_asked_for() {
    assert_eq!(read(&[Some(8)], &[(WHOLE, one(8.0))]), [one(8.0)]);
}

#[test]
fn a_whole_array_without_an_index_is_no_element() {
    assert_eq!(read(&[Some(8)], &[(WHOLE, array())]), [NO_VALUE]);
}

/// An array's size is an Unsigned: without an index only one can be it.
#[test]
fn a_size_without_an_index_is_an_unsigned() {
    assert_eq!(read(&[Some(0)], &[(WHOLE, one(16.0))]), [NO_VALUE]);
    assert_eq!(read(&[Some(0)], &[(WHOLE, unsigned(16))]), [unsigned(16)]);
}

#[test]
fn two_values_without_an_index_are_neither_the_element() {
    let sent = [(WHOLE, one(8.0)), (WHOLE, one(9.0))];
    assert_eq!(read(&[Some(8)], &sent), [NO_VALUE]);
}

/// The maintainer's decision of 2026-12-23: the order isn't trusted.
#[test]
fn two_elements_answered_without_indexes_have_no_value() {
    let sent = [(WHOLE, one(8.0)), (WHOLE, one(9.0))];
    let read = read(&[Some(8), Some(9)], &sent);
    assert_eq!(read, [NO_VALUE, NO_VALUE]);
}

#[test]
fn a_value_without_an_index_beside_an_element_is_not_the_other() {
    let sent = [(Some(8), one(8.0)), (WHOLE, one(9.0))];
    assert_eq!(read(&[Some(8), Some(9)], &sent), [one(8.0), NO_VALUE]);
}

#[test]
fn errors_without_an_index_go_in_order() {
    let unknown = || Err(refused(ErrorCode::UNKNOWN_PROPERTY));
    let sent = [(WHOLE, no_array()), (WHOLE, unknown())];
    assert_eq!(read(&[Some(8), Some(9)], &sent), [no_array(), unknown()]);
    // Beside an element by its index, whichever comes first.
    let mut sent = [(Some(8), one(8.0)), (WHOLE, unknown())];
    assert_eq!(read(&[Some(8), Some(9)], &sent), [one(8.0), unknown()]);
    sent.reverse();
    assert_eq!(read(&[Some(8), Some(9)], &sent), [one(8.0), unknown()]);
}

/// The one bad reference doesn't change what the correct one reads.
#[test]
fn an_index_of_no_array_is_an_error_beside_the_whole_property() {
    let sent = [(WHOLE, no_array()), (WHOLE, one(1.0))];
    assert_eq!(read(&[Some(3), WHOLE], &sent), [no_array(), one(1.0)]);
}

#[test]
fn of_two_values_without_an_index_the_whole_property_has_the_second() {
    let sent = [(WHOLE, one(3.0)), (WHOLE, array())];
    assert_eq!(read(&[Some(3), WHOLE], &sent), [NO_VALUE, array()]);
}

/// The issue's second limit: one value without an index, for an element and
/// the whole property, is the whole.
#[test]
fn one_value_without_an_index_is_the_whole_property_before_an_element() {
    let read = read(&[Some(3), WHOLE], &[(WHOLE, one(3.0))]);
    assert_eq!(read, [NO_VALUE, one(3.0)]);
}

/// The issue's third limit: the value may be the whole property sent out of
/// order, or the element without its index, so neither reference has it.
#[test]
fn a_value_then_an_error_without_indexes_give_the_whole_property_the_error() {
    let error = || Err(refused(ErrorCode::READ_ACCESS_DENIED));
    for value in [one(3.0), array()] {
        let sent = [(WHOLE, value), (WHOLE, error())];
        assert_eq!(read(&[Some(3), WHOLE], &sent), [NO_VALUE, error()]);
    }
}

/// Another reference to the property counts wherever the batch has it, and
/// one to another object or property doesn't.
#[test]
fn the_one_reference_is_counted_over_the_whole_batch() {
    let (ao, other) = (output(1), output(2));
    let eighth: &[_] = &[(P, Some(8))];
    let sent = vec![result(ao, &[(P, WHOLE, one(8.0))])];
    let twice = rows(&[
        (ao, eighth),
        (other, &[(NAME, WHOLE)]),
        (ao, &[(P, Some(9))]),
    ]);
    assert!(
        matched(None, &twice, sent.clone())
            .1
            .iter()
            .all(|(_, r)| *r == Err(Missing))
    );
    let once = rows(&[(ao, eighth), (other, eighth), (ao, &[(NAME, WHOLE)])]);
    let (_, read) = matched(None, &once, sent);
    assert_eq!(read[0].1, Ok(vec![(P, one(8.0))]));
    assert_eq!((&read[1].1, &read[2].1), (&Err(Missing), &Err(Missing)));
}

/// A row that took nothing is missing, a result with no element in it
/// included; one that took anything has an entry for each reference, in
/// the order asked, a refused one its error. What nobody asked for is
/// dropped.
#[test]
fn a_row_is_missing_only_when_nothing_answers_it() {
    let ao = output(1);
    let batch = rows(&[(ao, &[(NAME, WHOLE), (P, Some(8)), (ID, WHOLE)])]);
    let missing = [
        vec![],
        vec![result(ao, &[])],
        vec![result(output(2), &[(NAME, WHOLE, one(2.0))])],
        vec![result(ao, &[(P, Some(9), one(9.0))])],
    ];
    for answer in missing {
        assert_eq!(
            matched(None, &batch, answer.clone()).1,
            [(0, Err(Missing))],
            "{answer:?}"
        );
    }
    let unasked = PropertyIdentifier::UNITS;
    let sent = [
        (ID, WHOLE, no_array()),
        (unasked, WHOLE, one(62.0)),
        (P, Some(8), one(8.0)),
    ];
    let (_, read) = matched(None, &batch, vec![result(ao, &sent)]);
    let entries = vec![(NAME, NO_VALUE), (P, one(8.0)), (ID, no_array())];
    assert_eq!(read, [(0, Ok(entries))]);
}

/// What a batch of the wildcard's Object_Identifier and `watched` of device
/// 7 reads, in that order, of `answer` with its results as they are and
/// reversed, which must be the same.
fn beside_the_wildcard(
    watched: PropertyIdentifier,
    mut answer: Vec<ReadAccessResult>,
) -> [Result<Held, Missing>; 2] {
    let batch = rows(&[
        (wildcard(), &[(ID, WHOLE)]),
        (device(7), &[(watched, WHOLE)]),
    ]);
    let read = |answer| {
        let (_, read) = matched(None, &batch, answer);
        let entry = |at: usize| read[at].1.clone().map(|mut entries| entries.remove(0).1);
        [entry(0), entry(1)]
    };
    let forward = read(answer.clone());
    answer.reverse();
    assert_eq!(read(answer), forward, "in either order");
    forward
}

fn identifier(instance: u32) -> Held {
    let device = PropertyValue::ObjectIdentifier(device(instance));
    Ok(encoded(&[device]))
}

/// A device watched for its own Object_Name beside the question of which
/// device answers.
#[test]
fn a_device_s_name_beside_the_wildcard_row() {
    let id = result(device(7), &[(ID, WHOLE, identifier(7))]);
    let name = result(device(7), &[(NAME, WHOLE, one(7.0))]);
    let read = beside_the_wildcard(NAME, vec![id.clone(), name.clone()]);
    assert_eq!(read, [Ok(identifier(7)), Ok(one(7.0))]);
    // Either left out: the other keeps its own.
    assert_eq!(
        beside_the_wildcard(NAME, vec![id]),
        [Ok(identifier(7)), Err(Missing)]
    );
    assert_eq!(
        beside_the_wildcard(NAME, vec![name]),
        [Err(Missing), Ok(one(7.0))]
    );
    // The two results joined in one.
    let joined = [(NAME, WHOLE, one(7.0)), (ID, WHOLE, identifier(7))];
    let read = beside_the_wildcard(NAME, vec![result(device(7), &joined)]);
    assert_eq!(read, [Ok(identifier(7)), Ok(one(7.0))]);
}

/// A device watched for the very property that question reads: one result
/// is the point's, and the question has none.
#[test]
fn a_device_s_identifier_beside_the_wildcard_row() {
    let id = result(device(7), &[(ID, WHOLE, identifier(7))]);
    let read = beside_the_wildcard(ID, vec![id.clone(), id.clone()]);
    assert_eq!(read, [Ok(identifier(7)), Ok(identifier(7))]);
    assert_eq!(
        beside_the_wildcard(ID, vec![id]),
        [Err(Missing), Ok(identifier(7))]
    );
    // A device without the wildcard refuses it under that instance.
    let refusal = result(wildcard(), &[(ID, WHOLE, no_array())]);
    let id = result(device(7), &[(ID, WHOLE, identifier(7))]);
    let read = beside_the_wildcard(ID, vec![refusal, id]);
    assert_eq!(read, [Ok(no_array()), Ok(identifier(7))]);
}

/// Another device at the address names itself in the wildcard's result and
/// has no Device object of the watched instance: neither row takes the
/// other's result, whichever is there.
#[test]
fn another_device_s_answers_stay_with_their_rows() {
    let unknown = || -> Held {
        let (class, code) = (ErrorClass::OBJECT, ErrorCode::UNKNOWN_OBJECT);
        Err(PropertyError::Remote(RemoteError::Error { class, code }))
    };
    for watched in [NAME, ID] {
        let own = result(device(9), &[(ID, WHOLE, identifier(9))]);
        let error = result(device(7), &[(watched, WHOLE, unknown())]);
        let read = beside_the_wildcard(watched, vec![own.clone(), error.clone()]);
        assert_eq!(read, [Ok(identifier(9)), Ok(unknown())], "{watched:?}");
        let read = beside_the_wildcard(watched, vec![own]);
        assert_eq!(read, [Ok(identifier(9)), Err(Missing)], "{watched:?}");
        let read = beside_the_wildcard(watched, vec![error]);
        assert_eq!(read, [Err(Missing), Ok(unknown())], "{watched:?}");
    }
}

/// The wildcard may stand for a Device object the batch also names, so
/// elements of one array asked for through both and answered without their
/// indexes are as ambiguous as through one.
#[test]
fn the_wildcard_counts_as_a_reference_to_the_named_device() {
    let list = PropertyIdentifier::OBJECT_LIST;
    let unindexed = |instance| result(device(instance), &[(list, WHOLE, identifier(1))]);
    let both = rows(&[
        (wildcard(), &[(list, Some(1))]),
        (device(7), &[(list, Some(2))]),
    ]);
    let missing = [(0, Err(Missing)), (1, Err(Missing))];
    assert_eq!(matched(None, &both, vec![unindexed(7)]).1, missing);
    assert_eq!(
        matched(None, &both, vec![unindexed(7), unindexed(7)]).1,
        missing
    );
    // Another device's can only be the wildcard's.
    let (_, read) = matched(None, &both, vec![unindexed(9)]);
    assert_eq!(read[0].1, Ok(vec![(list, identifier(1))]));
    assert_eq!(read[1].1, Err(Missing));
}

/// The proof a batch carries (#3234) takes its element before the rows: a
/// row that reads the same was not asked for and has the same value, and the
/// wildcard's row has the element after it. An answer without one leaves the
/// rows what they have.
#[test]
fn a_proof_and_a_row_that_reads_the_same_share_an_element() {
    let proof = Proof::of(7).unwrap();
    let batch = rows(&[
        (wildcard(), &[(ID, WHOLE)]),
        (device(7), &[(ID, WHOLE), (NAME, WHOLE)]),
        (output(1), &[(P, WHOLE)]),
    ]);
    let id = |instance| {
        Ok(encoded(&[PropertyValue::ObjectIdentifier(device(
            instance,
        ))]))
    };
    let rest = [
        result(device(7), &[(NAME, WHOLE, one(2.0))]),
        result(output(1), &[(P, WHOLE, one(3.0))]),
    ];
    let own = result(device(7), &[(ID, WHOLE, id(7))]);
    let gateway = result(device(8), &[(ID, WHOLE, id(8))]);
    let read = |results: Vec<ReadAccessResult>| {
        let (held, rows) = matched(Some(proof), &batch, results);
        let rows: Vec<_> = rows.into_iter().map(|(_, read)| read).collect();
        (held, rows)
    };
    let named = Ok(vec![(ID, id(7)), (NAME, one(2.0))]);
    let output = Ok(vec![(P, one(3.0))]);
    let all = [&[own.clone(), gateway.clone()][..], &rest].concat();
    let wild = Ok(vec![(ID, id(8))]);
    let expected = vec![wild.clone(), named.clone(), output.clone()];
    assert_eq!(read(all), (Ok(()), expected.clone()));
    let without = [&[gateway][..], &rest].concat();
    assert_eq!(read(without), (Err(Unproven::Unclear), expected));
    let alone = [&[own][..], &rest].concat();
    assert_eq!(read(alone), (Ok(()), vec![Err(Missing), named, output]));
}
