//! Reads that carry a proof (#3234), against the lab device: where the proof
//! goes, that no row is given without it, and what a read says that ends for
//! want of it. Another device takes the address by the script of the link:
//! it has the same objects, but every value of its is [`FOREIGN`].

use std::time::Duration;

use bacnet_client::client::{ClientConfig, ClientOptions};
use bacnet_services::read_property::{ReadPropertyACK, ReadPropertyRequest};
use bacnet_services::rpm::{
    ReadAccessResult, ReadPropertyMultipleACK, ReadPropertyMultipleRequest, ReadResultElement,
};
use bacnet_transport::loopback::LoopbackTransport;
use bacnet_transport::test_transport::TestTransport;
use bacnet_types::enums::{AbortReason, ErrorClass, RejectReason};
use bacnet_types::request_settings::RequestSettings;

use super::super::isolate::{self, Isolated, Way};
use super::super::{Cut, MAX_BATCH_PROPERTIES, Missing, Room, batches, specifications};
use super::*;
use crate::client::Client;
use crate::client::read_many_tests::{Script, Service, scripted, scripted_request};
use crate::client::tests::{LAB, lab_at, lab_on, lab_with, stop};
use crate::format::RawRow;
use crate::limits::RequestLimits;

pub(super) const VALUE: PropertyIdentifier = PropertyIdentifier::PRESENT_VALUE;
const FLAGS: PropertyIdentifier = PropertyIdentifier::STATUS_FLAGS;
pub(super) const UNITS: PropertyIdentifier = PropertyIdentifier::UNITS;
const NAME: PropertyIdentifier = PropertyIdentifier::OBJECT_NAME;

/// Every value of the other device's.
const FOREIGN: f32 = 99.0;

/// The key of the probes, which is no row's.
pub(super) const PROBE: usize = usize::MAX;

pub(super) type Link = fn(LoopbackTransport) -> TestTransport;

/// An answer's element for a property: what it holds, none if it is left out.
type Said = Option<Result<Vec<u8>, (ErrorClass, ErrorCode)>>;

const NO_SUCH_DEVICE: Said = Some(Err((ErrorClass::OBJECT, ErrorCode::UNKNOWN_OBJECT)));

pub(super) fn proof() -> Proof {
    Proof::of(LAB).unwrap()
}

fn oid(object_type: ObjectType, instance: u32) -> ObjectIdentifier {
    ObjectIdentifier::new(object_type, instance).unwrap()
}

pub(super) fn input() -> ObjectIdentifier {
    oid(ObjectType::ANALOG_INPUT, 1)
}

pub(super) fn output() -> ObjectIdentifier {
    oid(ObjectType::ANALOG_OUTPUT, 1)
}

pub(super) fn row(
    key: usize,
    object: ObjectIdentifier,
    wanted: &[PropertyIdentifier],
) -> BatchRow<usize> {
    BatchRow {
        key,
        object,
        wanted: wanted.iter().map(|property| (*property, None)).collect(),
        one_by_one: wanted.len(),
        origin: None,
        cut: Cut::No,
    }
}

/// `count` rows of one property each, of the input and the output in turn.
pub(super) fn rows(count: usize) -> Vec<BatchRow<usize>> {
    let object = |key| if key % 2 == 0 { input() } else { output() };
    (0..count).map(|k| row(k, object(k), &[VALUE])).collect()
}

fn real(value: f32) -> Vec<u8> {
    [&[0x44][..], &value.to_be_bytes()].concat()
}

/// The answer to the ReadPropertyMultiple `data`, `proof` for the lab
/// device's Object_Identifier and [`FOREIGN`] for the rest.
fn answers(data: &[u8], proof: &Said) -> Script {
    let request = ReadPropertyMultipleRequest::decode(data).unwrap();
    let specs = request.list_of_read_access_specs.into_iter();
    let list_of_read_access_results = specs
        .map(|spec| {
            let object = spec.object_identifier;
            let elements = spec.list_of_property_references.iter().filter_map(|asked| {
                let (property, index) = (asked.property_identifier, asked.property_array_index);
                let said = match super::tests::proof().reads(object, (property, index)) {
                    true => proof.clone()?,
                    false => Ok(real(FOREIGN)),
                };
                Some(ReadResultElement {
                    property_identifier: property,
                    property_array_index: index,
                    error: said.as_ref().err().copied(),
                    property_value: said.ok().map(Bytes::from),
                })
            });
            ReadAccessResult {
                object_identifier: object,
                list_of_results: elements.collect(),
            }
        })
        .filter(|result| !result.list_of_results.is_empty())
        .collect();
    let mut ack = BytesMut::new();
    ReadPropertyMultipleACK {
        list_of_read_access_results,
    }
    .encode(&mut ack)
    .unwrap();
    Script::Ack(ack.to_vec())
}

/// What the other device answers.
pub(super) fn another(service: Service, data: &[u8]) -> Script {
    if service == Service::Rpm {
        return answers(data, &NO_SUCH_DEVICE);
    }
    let asked = ReadPropertyRequest::decode(data).unwrap();
    if asked.object_identifier == oid(ObjectType::DEVICE, LAB) {
        return Script::Error(ErrorClass::OBJECT, ErrorCode::UNKNOWN_OBJECT);
    }
    let mut ack = BytesMut::new();
    ReadPropertyACK {
        object_identifier: asked.object_identifier,
        property_identifier: asked.property_identifier,
        property_array_index: asked.property_array_index,
        property_value: real(FOREIGN),
    }
    .encode(&mut ack)
    .unwrap();
    Script::Ack(ack.to_vec())
}

/// A request that went out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Went {
    /// A ReadPropertyMultiple with the proof first, and so many references
    /// more, none of them the proof's.
    Proven(usize),
    /// One with as many references and no proof.
    Bare(usize),
    /// A ReadProperty of the proof.
    Proof,
    /// One of anything else.
    Ask,
}
use Went::{Ask as Asks, Bare, Proof as Alone, Proven};

/// The requests for properties `client` sent, in order.
pub(super) fn went(client: &Client<TestTransport>) -> Vec<Went> {
    let sent = client.low_level().transport().sent().frames();
    let requests = sent
        .iter()
        .filter_map(|frame| scripted_request(&frame.npdu));
    requests
        .map(|(service, _, data)| {
            if service == Service::Rp {
                let asked = ReadPropertyRequest::decode(data).unwrap();
                let property = (asked.property_identifier, asked.property_array_index);
                let own = proof().reads(asked.object_identifier, property);
                return if own { Alone } else { Asks };
            }
            let request = ReadPropertyMultipleRequest::decode(data).unwrap();
            let specs = &request.list_of_read_access_specs;
            let asked = |specs: &[ReadAccessSpecification]| -> usize {
                let references = specs.iter().map(|spec| &spec.list_of_property_references);
                references.map(Vec::len).sum()
            };
            let own = proof().specification();
            match specs.iter().filter(|spec| **spec == own).count() {
                0 => Bare(asked(specs)),
                1 if specs[0] == own => Proven(asked(&specs[1..])),
                _ => panic!("the proof is not the first, or not the only one: {specs:?}"),
            }
        })
        .collect()
}

/// `rows` read by [`isolate::read`] over `link`, with the proof, and by
/// ReadPropertyMultiple if `rpm`; and the requests that took.
pub(super) async fn read(
    link: Link,
    rows: &[BatchRow<usize>],
    rpm: bool,
) -> (Isolated<usize>, Vec<Went>) {
    let (client, server) = lab_on(link).await;
    let (tries, at) = (Tries::default(), lab_at());
    let way = Way::to(client.low_level(), client.limits(), &at, &tries).await;
    let way = way.unwrap().proving(proof());
    let probes = proof().probes(PROBE, 2, false, tries.clone());
    let read = isolate::read(&way, Room::default(), rows, rpm, &probes).await;
    let went = went(&client);
    drop(way);
    stop(client, server).await;
    (read.unwrap(), went)
}

pub(super) fn keys(read: &Batched<usize>) -> Vec<usize> {
    read.rows.iter().map(|(key, _)| *key).collect()
}

/// `rows` hold no value of the other device's.
pub(super) fn assert_own(rows: &[(usize, Result<Vec<RawRow>, Missing>)]) {
    let foreign = Ok(Bytes::from(real(FOREIGN)));
    for (key, read) in rows {
        let read = read.as_ref().expect("a row the device answers");
        assert!(read.iter().all(|(_, value)| *value != foreign), "{key}");
    }
}

/// The issue's table of what a proof's answer says, and what no proof is of.
#[test]
fn a_proof_holds_by_the_same_identifier_only() {
    let object = |object: ObjectIdentifier| {
        let mut value = BytesMut::new();
        encode_app_object_id(&mut value, &object);
        Ok(value.freeze())
    };
    let refused = |class, code| {
        let error = bacnet_types::error::RemoteError::Error { class, code };
        Err(PropertyError::Remote(error))
    };
    let held = object(oid(ObjectType::DEVICE, LAB));
    assert_eq!(held, Ok(proof().value()));
    let two = [proof().value(), proof().value()].concat();
    for (answer, says) in [
        (held, Ok(())),
        (
            object(oid(ObjectType::DEVICE, LAB + 1)),
            Err(Unproven::Refuted),
        ),
        (
            object(oid(ObjectType::ANALOG_INPUT, LAB)),
            Err(Unproven::Refuted),
        ),
        (
            refused(ErrorClass::OBJECT, ErrorCode::UNKNOWN_OBJECT),
            Err(Unproven::Refuted),
        ),
        (
            refused(ErrorClass::PROPERTY, ErrorCode::UNKNOWN_PROPERTY),
            Err(Unproven::Unclear),
        ),
        (Err(PropertyError::NoValue), Err(Unproven::Unclear)),
        (Ok(Bytes::from(real(1.0))), Err(Unproven::Unclear)),
        (Ok(Bytes::from(two)), Err(Unproven::Unclear)),
        (Ok(Bytes::new()), Err(Unproven::Unclear)),
    ] {
        assert_eq!(proof().judge(&answer), says, "{answer:?}");
    }
    assert_eq!(Proof::of(ObjectIdentifier::WILDCARD_INSTANCE), None);
    assert_eq!(Proof::of(u32::MAX), None);
}

/// Every request of a read has it first, and it costs none of its own: the
/// same rows come of as many requests as without it, which have none.
#[tokio::test(start_paused = true)]
async fn every_batch_carries_the_proof_first() {
    let link: Link = |inner| scripted(inner, |_, _, _| Script::Forward);
    let rows = rows(40);
    let (proven, sent) = read(link, &rows, true).await;
    assert_eq!(sent, [Proven(16), Proven(16), Proven(8)]);
    assert_eq!(proven.read.unproven, None);
    assert_eq!(proven.read.together, [0..16, 16..32, 32..40]);

    let (client, server) = lab_on(link).await;
    let (low, limits) = (client.low_level(), client.limits());
    let bare = super::super::read(low, limits, &lab_at(), &rows, true).await;
    assert_eq!(went(&client), [Bare(16), Bare(16), Bare(8)]);
    assert_eq!(proven.read.rows, bare.unwrap().rows);
    stop(client, server).await;
}

/// Acceptance: ten rows of three properties, and sixteen of two, each fit in
/// one request with the proof, which counts neither as a row nor as a
/// property. By octets it adds 9 to a request and 16 to an answer: what a
/// poll reads of either fits a device that takes 480 at once.
#[tokio::test(start_paused = true)]
async fn the_proof_counts_toward_no_limit() {
    let link: Link = |inner| scripted(inner, |_, _, _| Script::Forward);
    let of = |count: usize, wanted: &[PropertyIdentifier]| -> Vec<_> {
        (0..count).map(|key| row(key, input(), wanted)).collect()
    };
    for (rows, references) in [
        (of(10, &[VALUE, FLAGS, UNITS]), 30),
        (of(16, &[VALUE, FLAGS]), MAX_BATCH_PROPERTIES),
    ] {
        let (all, sent) = read(link, &rows, true).await;
        assert_eq!(sent, [Proven(references)]);
        assert_eq!(all.read.answered, references, "the proof aside");
        assert_eq!(keys(&all.read).len(), rows.len());

        let [batch] = batches(&rows, Room::default()).collect::<Vec<_>>()[..] else {
            panic!("more than one batch");
        };
        let request = |proof| {
            let mut data = BytesMut::new();
            ReadPropertyMultipleRequest {
                list_of_read_access_specs: specifications(proof, batch),
            }
            .encode(&mut data)
            .unwrap();
            data.len()
        };
        // Every row's values as the lab answers them, and the proof's.
        let answer = |proof: Option<Proof>| {
            let element = |(property, value): &RawRow| ReadResultElement {
                property_identifier: *property,
                property_array_index: None,
                property_value: value.clone().ok(),
                error: None,
            };
            let result = |object, rows: &[RawRow]| ReadAccessResult {
                object_identifier: object,
                list_of_results: rows.iter().map(element).collect(),
            };
            let own = proof.map(|proof| {
                let (device, (property, _)) = proof.reference();
                result(device, &[(property, Ok(proof.value()))])
            });
            let read = all.read.rows.iter();
            let rows = read.map(|(_, rows)| result(input(), rows.as_ref().unwrap()));
            let mut data = BytesMut::new();
            ReadPropertyMultipleACK {
                list_of_read_access_results: own.into_iter().chain(rows).collect(),
            }
            .encode(&mut data)
            .unwrap();
            data.len()
        };
        assert_eq!(request(Some(proof())) - request(None), 9);
        assert_eq!(answer(Some(proof())) - answer(None), 16);
        // With the headers of an unsegmented request and of its answer.
        assert!(4 + request(Some(proof())) <= 480);
        assert!(3 + answer(Some(proof())) <= 480);
    }
}

/// Acceptance: another device takes the address during a read, or answered
/// there from its start. The read ends with its first answer: no row is
/// given, those proven before included, no further request goes, and nothing
/// is learnt of the service or of sizes, nor said of a silent object.
#[tokio::test(start_paused = true)]
async fn no_row_is_given_once_another_device_answers() {
    /// From the `from`th ReadPropertyMultiple on, the other device answers.
    fn from(service: Service, n: usize, data: &[u8], from: usize) -> Script {
        match service {
            Service::Rpm if n >= from => another(service, data),
            _ => Script::Forward,
        }
    }
    let cases: [(&str, Link, usize, bool, &[Went]); 9] = [
        (
            "from the start",
            |inner| scripted(inner, |s, n, d| from(s, n, d, 0)),
            40,
            true,
            &[Proven(16)],
        ),
        (
            "after the first of three",
            |inner| scripted(inner, |s, n, d| from(s, n, d, 1)),
            40,
            true,
            &[Proven(16), Proven(16)],
        ),
        (
            "after the second",
            |inner| scripted(inner, |s, n, d| from(s, n, d, 2)),
            40,
            true,
            &[Proven(16), Proven(16), Proven(8)],
        ),
        (
            "within a batch that was split",
            |inner| {
                scripted(inner, |s, n, d| match (s, n) {
                    (Service::Rpm, 0) => Script::Abort(AbortReason::SEGMENTATION_NOT_SUPPORTED),
                    _ => from(s, n, d, 2),
                })
            },
            4,
            true,
            &[Proven(4), Alone, Proven(1), Proven(1)],
        ),
        (
            "among rows asked alone after a silence",
            |inner| {
                scripted(inner, |s, n, d| match (s, n) {
                    (Service::Rpm, 0) => Script::Silent,
                    _ => from(s, n, d, 2),
                })
            },
            4,
            true,
            &[Proven(4), Alone, Proven(1), Proven(1)],
        ),
        (
            "with the silence",
            |inner| {
                scripted(inner, |s, _, d| match s {
                    Service::Rpm => Script::Silent,
                    Service::Rp => another(s, d),
                })
            },
            4,
            true,
            &[Proven(4), Alone],
        ),
        (
            "by ReadProperty, after two of four",
            |inner| {
                scripted(inner, |s, n, d| match n {
                    0..=2 => Script::Forward,
                    _ => another(s, d),
                })
            },
            4,
            false,
            &[Alone, Asks, Asks, Asks, Asks, Alone],
        ),
        (
            "failing the whole request for the proof's sake",
            |inner| {
                scripted(inner, |s, _, d| match s {
                    Service::Rpm => Script::Error(ErrorClass::OBJECT, ErrorCode::UNKNOWN_OBJECT),
                    Service::Rp => another(s, d),
                })
            },
            4,
            true,
            &[Proven(4), Alone],
        ),
        (
            "refusing the service",
            |inner| {
                scripted(inner, |s, _, d| match s {
                    Service::Rpm => Script::Reject(RejectReason::UNRECOGNIZED_SERVICE),
                    Service::Rp => another(s, d),
                })
            },
            4,
            true,
            &[Proven(4), Alone],
        ),
    ];
    for (when, link, count, rpm, expected) in cases {
        let (Isolated { read, found }, sent) = read(link, &rows(count), rpm).await;
        assert_eq!(sent, expected, "{when}");
        assert_eq!(read.unproven, Some(Unproven::Refuted), "{when}");
        assert!(read.rows.is_empty(), "{when}");
        assert!(read.stopped.is_none() && !read.partial, "{when}");
        assert!(!read.refused_rpm && !read.too_large, "{when}");
        assert_eq!((read.answered, &read.together[..]), (0, &[][..]), "{when}");
        if let Some(found) = found {
            assert!(found.silent.is_empty() && found.mute.is_empty(), "{when}");
            assert!(found.unasked.is_empty(), "{when}");
            assert_eq!((found.missed, found.served), (None, 0), "{when}");
        }
    }
}

/// An answer that says nothing of the device: its rows aren't given and the
/// read ends, but those proven before stay. So it is when the proof is asked
/// alone, and then the failed request teaches nothing.
#[tokio::test(start_paused = true)]
async fn an_answer_without_the_proof_gives_no_row() {
    const DENIED: (ErrorClass, ErrorCode) = (ErrorClass::PROPERTY, ErrorCode::READ_ACCESS_DENIED);
    fn second(service: Service, n: usize, data: &[u8], proof: &Said) -> Script {
        match (service, n) {
            (Service::Rpm, 1) => answers(data, proof),
            _ => Script::Forward,
        }
    }
    let links: [Link; 3] = [
        |inner| scripted(inner, |s, n, d| second(s, n, d, &Some(Err(DENIED)))),
        |inner| scripted(inner, |s, n, d| second(s, n, d, &None)),
        |inner| scripted(inner, |s, n, d| second(s, n, d, &Some(Ok(real(1.0))))),
    ];
    for link in links {
        let (Isolated { read, found }, sent) = read(link, &rows(40), true).await;
        assert_eq!(sent, [Proven(16), Proven(16)]);
        assert_eq!(read.unproven, Some(Unproven::Unclear));
        assert_eq!(keys(&read), Vec::from_iter(0..16));
        assert_own(&read.rows);
        assert_eq!(read.answered, 16);
        assert_eq!(read.together, std::slice::from_ref(&(0..16)));
        assert!(read.stopped.is_none() && found.is_none());
    }
    let alone: Link = |inner| {
        scripted(inner, |service, _, _| match service {
            Service::Rpm => Script::Reject(RejectReason::UNRECOGNIZED_SERVICE),
            Service::Rp => Script::Error(DENIED.0, DENIED.1),
        })
    };
    let (Isolated { read, .. }, sent) = read(alone, &rows(4), true).await;
    assert_eq!(sent, [Proven(4), Alone]);
    assert_eq!(read.unproven, Some(Unproven::Unclear));
    assert!(read.rows.is_empty() && !read.refused_rpm);
}

/// The device fails a request as a whole and the proof, asked alone, holds:
/// the rows are read as they are without one. Rows read one property at a
/// time count with the next proof that holds, that of a batch if one comes.
#[tokio::test(start_paused = true)]
async fn a_failed_request_is_the_rows_own_once_the_proof_holds() {
    let refuses: Link = |inner| {
        scripted(inner, |service, _, _| match service {
            Service::Rpm => Script::Reject(RejectReason::UNRECOGNIZED_SERVICE),
            Service::Rp => Script::Forward,
        })
    };
    let (Isolated { read: all, .. }, sent) = read(refuses, &rows(4), true).await;
    assert_eq!(sent, [Proven(4), Alone, Asks, Asks, Asks, Asks, Alone]);
    assert_eq!((keys(&all), all.refused_rpm), (vec![0, 1, 2, 3], true));

    let too_large: Link = |inner| {
        scripted(inner, |service, n, _| match (service, n) {
            (Service::Rpm, 0) => Script::Abort(AbortReason::BUFFER_OVERFLOW),
            _ => Script::Forward,
        })
    };
    let (Isolated { read: all, .. }, sent) = read(too_large, &rows(3), true).await;
    assert_eq!(sent, [Proven(3), Alone, Proven(1), Proven(1), Proven(1)]);
    assert_eq!((keys(&all), all.too_large), (vec![0, 1, 2], true));

    let second_fails: Link = |inner| {
        scripted(inner, |service, n, _| match (service, n) {
            (Service::Rpm, 1) => Script::Abort(AbortReason::OTHER),
            _ => Script::Forward,
        })
    };
    let (Isolated { read: all, .. }, sent) = read(second_fails, &rows(40), true).await;
    let mut expected = vec![Proven(16), Proven(16), Alone];
    expected.extend([Asks; 16]);
    expected.push(Proven(8));
    assert_eq!(sent, expected);
    assert_eq!(keys(&all), Vec::from_iter(0..40));
    assert_eq!((all.unproven, all.refused_rpm), (None, false));
}

/// The proof asked alone after a failed request goes unanswered: the device
/// is asked for it again, as after any silence, and the rows one at a time.
#[tokio::test(start_paused = true)]
async fn a_proof_lost_after_a_failed_request_is_asked_again() {
    let link: Link = |inner| {
        scripted(inner, |service, n, _| match (service, n) {
            (Service::Rpm, 0) => Script::Abort(AbortReason::OTHER),
            (Service::Rp, 0) => Script::Silent,
            _ => Script::Forward,
        })
    };
    let (Isolated { read, found }, sent) = read(link, &rows(2), true).await;
    assert_eq!(sent, [Proven(2), Alone, Alone, Proven(1), Proven(1)]);
    assert_eq!(keys(&read), [0, 1]);
    let found = found.unwrap();
    assert_eq!((found.asked.0, found.missed), (vec![], None));
    assert!(read.stopped.is_none() && !read.refused_rpm);
}

/// By ReadProperty the proof goes before the first read and after the last,
/// and the rows are given only if it holds both times. One that goes
/// unanswered is asked again, as the probe that it is.
#[tokio::test(start_paused = true)]
async fn by_read_property_the_proof_holds_before_and_after() {
    /// The `nth` ReadProperty is answered as `script` says.
    fn nth(n: usize, nth: usize, script: Script) -> Script {
        if n == nth { script } else { Script::Forward }
    }
    const SOME: [Went; 6] = [Alone, Asks, Asks, Asks, Asks, Alone];
    let read = |link| read(link, &ROWS, false);
    static ROWS: std::sync::LazyLock<Vec<BatchRow<usize>>> = std::sync::LazyLock::new(|| rows(4));

    let (Isolated { read: all, .. }, sent) =
        read(|inner| scripted(inner, |_, _, _| Script::Forward)).await;
    assert_eq!(sent, SOME);
    assert_eq!((keys(&all), all.unproven), (vec![0, 1, 2, 3], None));
    assert_own(&all.rows);

    // The one after the last goes unanswered: the next finds the device
    // there, and brings nothing back. Then for good.
    let (Isolated { read: lost, found }, sent) =
        read(|inner| scripted(inner, |_, n, _| nth(n, 5, Script::Silent))).await;
    assert_eq!(sent, [&SOME[..], &[Alone]].concat());
    assert_eq!((keys(&lost), lost.unproven), (vec![], None));
    assert!(lost.stopped.is_none());
    assert_eq!(found.unwrap().unasked, [0, 1, 2, 3]);
    let (Isolated { read: gone, found }, sent) = read(|inner| {
        scripted(inner, |_, n, _| match n {
            0..=4 => Script::Forward,
            _ => Script::Silent,
        })
    })
    .await;
    assert_eq!(sent, [&SOME[..], &[Alone, Alone]].concat());
    assert_eq!((keys(&gone), gone.unproven), (vec![], None));
    assert!(gone.stopped.is_some(), "the device is silent");
    assert!(found.unwrap().silent.is_empty());

    // The one after the last says nothing of the device.
    let (Isolated { read: unclear, .. }, sent) = read(|inner| {
        scripted(inner, |_, n, _| {
            nth(n, 5, Script::Reject(RejectReason::OTHER))
        })
    })
    .await;
    assert_eq!(sent, SOME);
    assert_eq!(unclear.unproven, Some(Unproven::Unclear));
    assert!(unclear.rows.is_empty());

    // The first lost once.
    let (Isolated { read: late, .. }, sent) =
        read(|inner| scripted(inner, |_, n, _| nth(n, 0, Script::Silent))).await;
    assert_eq!(sent, [&[Alone], &SOME[..]].concat());
    assert_eq!((keys(&late), late.unproven), (vec![0, 1, 2, 3], None));
}

/// A read that ends for want of its proof wasn't answered throughout by the
/// device it is of, so it doesn't lower how often that one's requests go.
#[tokio::test(start_paused = true)]
async fn an_unproven_read_teaches_no_fewer_attempts() {
    let link: Link = |inner| {
        scripted(inner, |service, n, data| match (service, n) {
            (Service::Rpm, 0) => Script::Silent,
            (Service::Rpm, 2) => answers(data, &None),
            _ => Script::Forward,
        })
    };
    let config = ClientConfig {
        requests: RequestSettings::new()
            .with_apdu_timeout(Duration::from_secs(1))
            .with_apdu_retries(1),
        ..ClientConfig::default()
    };
    let (client, server) = lab_with(
        link,
        config,
        RequestLimits::new(0),
        ClientOptions::default(),
    )
    .await;
    let (tries, at) = (Tries::default(), lab_at());
    let way = Way::to(client.low_level(), client.limits(), &at, &tries).await;
    let way = way.unwrap().proving(proof());
    let probes = proof().probes(PROBE, 2, false, tries.clone());
    // The first is heard when sent again, the second is unclear, the third
    // is answered at once.
    for (unproven, needed) in [(None, 2), (Some(Unproven::Unclear), 2), (None, 1)] {
        let read = isolate::read(&way, Room::default(), &rows(2), true, &probes).await;
        assert_eq!(read.unwrap().read.unproven, unproven);
        assert_eq!(tries.needed().get(), needed);
    }
    drop(way);
    stop(client, server).await;
}

/// The client's own failure ends a read with what is proven, and fails it
/// if nothing is.
#[test]
fn a_read_the_client_cuts_off_has_what_is_proven() {
    let failure = || Error::unsupported("no such request");
    let mut read = Batched::none();
    read.rows.push((0, Ok(Vec::new())));
    read.holds();
    for key in [1, 2] {
        read.opens(key, true);
        read.rows.push((key, Ok(Vec::new())));
    }
    read.partial = true;
    read.cut_off(failure()).unwrap();
    assert_eq!(keys(&read), [0]);
    assert!(read.stopped.is_some() && !read.partial);

    let mut read = Batched::none();
    read.opens(0, true);
    read.rows.push((0, Ok(Vec::new())));
    assert!(read.cut_off(failure()).is_err());
}

/// A row may read what the proof reads, alone or with more: it isn't asked
/// for twice, by either service, and has the proof's value.
#[tokio::test(start_paused = true)]
async fn a_row_that_reads_the_same_has_the_proofs_answer() {
    let device = oid(ObjectType::DEVICE, LAB);
    let own = PropertyIdentifier::OBJECT_IDENTIFIER;
    let rows = [
        row(0, device, &[own]),
        row(1, input(), &[VALUE]),
        row(2, device, &[own, NAME]),
    ];
    let link: Link = |inner| scripted(inner, |_, _, _| Script::Forward);
    for (rpm, expected) in [
        (true, &[Proven(2)][..]),
        (false, &[Alone, Asks, Asks, Alone]),
    ] {
        let (Isolated { read, .. }, sent) = read(link, &rows, rpm).await;
        assert_eq!(sent, expected);
        let held = (own, Ok(proof().value()));
        let of = |at: usize| read.rows[at].1.as_ref().unwrap();
        assert_eq!(*of(0), std::slice::from_ref(&held));
        assert!(matches!(&of(1)[..], [(VALUE, Ok(_))]));
        assert_eq!(of(2)[0], held);
        assert!(matches!(&of(2)[1..], [(NAME, Ok(_))]));
    }
    let (Isolated { read: one, .. }, sent) = read(link, &rows[..1], true).await;
    assert_eq!((sent, keys(&one)), (vec![Proven(0)], vec![0]));

    // Asked alone by ReadProperty after a silence.
    let silent: Link = |inner| {
        scripted(inner, |service, _, _| match service {
            Service::Rpm => Script::Silent,
            Service::Rp => Script::Forward,
        })
    };
    let (Isolated { read: one, .. }, sent) = read(silent, &rows[2..], true).await;
    assert_eq!(sent, [Proven(1), Alone, Asks, Alone]);
    assert_eq!(
        one.rows[0].1.as_ref().unwrap()[0],
        (own, Ok(proof().value()))
    );
}

/// Rows that only ride with others come after the proof. A request failed
/// with both is asked again without the riders, never without the proof.
#[tokio::test(start_paused = true)]
async fn riders_are_dropped_and_the_proof_is_not() {
    let any = oid(ObjectType::DEVICE, ObjectIdentifier::WILDCARD_INSTANCE);
    let mut rows = rows(3);
    rows[0] = row(0, any, &[PropertyIdentifier::OBJECT_IDENTIFIER]);
    rows[0].one_by_one = 0;
    let link: Link = |inner| {
        scripted(inner, |service, n, _| match (service, n) {
            (Service::Rpm, 0) => Script::Abort(AbortReason::OTHER),
            _ => Script::Forward,
        })
    };
    let (Isolated { read, .. }, sent) = read(link, &rows, true).await;
    assert_eq!(sent, [Proven(3), Alone, Proven(2)]);
    assert_eq!(keys(&read), [1, 2]);
    assert!(read.riders_refused.is_some_and(|riders| riders.blamed));
}
