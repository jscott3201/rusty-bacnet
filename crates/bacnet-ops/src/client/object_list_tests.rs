//! [`ListRead::decoded`]: whether an Object_List read holds all the device
//! sent, on the scripted lab link, read whole and an element at a time
//! (#3130). On paused time.

use bacnet_transport::loopback::LoopbackTransport;
use bacnet_transport::test_transport::TestTransport;
use bacnet_types::enums::{AbortReason, ObjectType};

use super::read_many_tests::{Script, Service, scripted};
use super::tests::{lab_device, lab_on, oid, stop};

/// A ReadProperty of the lab device's Object_List, which its ack repeats.
const LIST: [u8; 7] = [0x0C, 0x02, 0x00, 0x03, 0xE9, 0x19, 0x4C];
/// Device 1001, the lab device.
const DEVICE: &[u8] = &[0xC4, 0x02, 0x00, 0x03, 0xE9];
/// Analog Value 1.
const VALUE: &[u8] = &[0xC4, 0x00, 0x80, 0x00, 0x01];
/// Both.
const BOTH: &[u8] = &[0xC4, 0x02, 0x00, 0x03, 0xE9, 0xC4, 0x00, 0x80, 0x00, 0x01];
/// Device 1001 twice.
const TWICE: &[u8] = &[0xC4, 0x02, 0x00, 0x03, 0xE9, 0xC4, 0x02, 0x00, 0x03, 0xE9];
/// Device 1001, then a Real three octets long, which is no value.
const MALFORMED_END: &[u8] = &[0xC4, 0x02, 0x00, 0x03, 0xE9, 0x43, 0, 0, 0];
/// Device 1001, then a Null.
const NULL_END: &[u8] = &[0xC4, 0x02, 0x00, 0x03, 0xE9, 0x00];

/// How the lab device gives its Object_List.
#[derive(Debug)]
enum List {
    /// In one answer, these octets.
    Whole(&'static [u8]),
    /// Only by index, each element these octets.
    Elements([&'static [u8]; 2]),
}

/// Each way, whether it says all it was asked, and how many objects of it
/// are kept.
const CASES: [(List, bool, usize); 10] = [
    (List::Whole(BOTH), true, 2),
    (List::Whole(MALFORMED_END), false, 0),
    (List::Whole(NULL_END), false, 1),
    (List::Elements([DEVICE, VALUE]), true, 2),
    (List::Elements([DEVICE, &[0x43, 0, 0, 0]]), false, 1),
    (List::Elements([DEVICE, &[]]), false, 1),
    (List::Elements([DEVICE, BOTH]), false, 3),
    (List::Elements([DEVICE, DEVICE]), false, 2),
    (List::Elements([NULL_END, VALUE]), false, 2),
    (List::Whole(TWICE), true, 2),
];

/// The lab link, its Object_List as case `CASE` gives it.
fn list<const CASE: usize>(inner: LoopbackTransport) -> TestTransport {
    scripted(inner, |service, _, data| {
        let (Service::Rp, Some(index)) = (service, data.strip_prefix(&LIST)) else {
            return Script::Forward;
        };
        let value = match (&CASES[CASE].0, index) {
            (List::Whole(octets), []) => octets,
            (List::Elements(_), []) => {
                return Script::Abort(AbortReason::SEGMENTATION_NOT_SUPPORTED);
            }
            (List::Elements(_), [0x29, 0]) => &[0x21, 2][..],
            (List::Elements(elements), [0x29, index]) => elements[usize::from(*index) - 1],
            _ => return Script::Forward,
        };
        Script::Ack([data, &[0x3E], value, &[0x3F]].concat())
    })
}

/// Case `CASE`.
async fn check<const CASE: usize>() {
    let (how, decoded, kept) = &CASES[CASE];
    let (client, server) = lab_on(list::<CASE>).await;
    let read = lab_device(&client).await.list_objects().await.unwrap();
    assert_eq!(read.decoded, *decoded, "{how:?}: {read:?}");
    assert_eq!(read.objects.len(), *kept, "{how:?}: {read:?}");
    assert_eq!(
        read.objects.first().copied(),
        (*kept > 0).then(|| oid(ObjectType::DEVICE, 1001))
    );
    assert_eq!(read.indexed, matches!(how, List::Elements(_)), "{how:?}");
    assert_eq!(read.stopped, None, "{how:?}");
    stop(client, server).await;
}

/// A list that decodes as object identifiers, each element one of its own,
/// is `decoded`. One with a value that doesn't decode or isn't an
/// identifier isn't, and read by index nor is one with an element that is
/// empty, holds two, was read before, or holds something else besides. One
/// that holds an object twice, read whole, hides nothing.
#[tokio::test(start_paused = true)]
async fn an_object_list_says_whether_it_decoded_whole() {
    check::<0>().await;
    check::<1>().await;
    check::<2>().await;
    check::<3>().await;
    check::<4>().await;
    check::<5>().await;
    check::<6>().await;
    check::<7>().await;
    check::<8>().await;
    check::<9>().await;
}
