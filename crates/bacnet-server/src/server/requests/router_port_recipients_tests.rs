//! A Notification Class Recipient_List that names a link address, on a
//! router's application port (#3291): every service that writes the list
//! refuses it, the list stays as it was, and storage never holds the
//! refused one.
//!
//! OBJECT 1, UNKNOWN_OBJECT 31; PROPERTY 2, VALUE_OUT_OF_RANGE 37.

use super::durable_write_wire_tests::{SIMPLE_ACK_ADD, SIMPLE_ACK_WRITE, destination};
use super::mutation_list_wire_tests::{ADD, change_list_error, list_request, wire};
use super::mutation_tests::{Fixture, oid, wpm};
use super::notification_class_durable_tests::ClassStorage;
use super::*;
use crate::server::test_transport::TestTransport;
use bacnet_encoding::constructed::encode_destination_list;
use bacnet_network::router::{BACnetRouter, RouterOptions, RouterPort};
use bacnet_objects::device::{DeviceConfig, DeviceObject};
use bacnet_objects::notification_class::{NotificationClass, NotificationClassPersistence};
use bacnet_services::common::BACnetPropertyValue;
use bacnet_services::object_mgmt::{CreateObjectRequest, ObjectSpecifier};
use bacnet_services::wpm::WriteAccessSpecification;
use bacnet_services::write_property::WritePropertyRequest;
use bacnet_types::constructed::{BACnetAddress, BACnetDestination, BACnetRecipient};
use std::sync::atomic::Ordering;

const RECIPIENT_LIST: PropertyIdentifier = PropertyIdentifier::RECIPIENT_LIST;

/// A router on network 1, and a link that stands on its application port.
async fn router_port() -> (BACnetRouter, TestTransport) {
    let ports = vec![RouterPort::new(TestTransport::new(), 1)];
    let started = BACnetRouter::start(ports, RouterOptions::new())
        .await
        .unwrap();
    let (router, port, _) = started.into_application_port();
    (router, TestTransport::builder().inner(port).build())
}

fn at(network_number: u16) -> BACnetDestination {
    BACnetDestination {
        recipient: BACnetRecipient::Address(BACnetAddress {
            network_number,
            mac_address: MacAddr::from_slice(&[7]),
        }),
        ..destination(1)
    }
}

/// A recipient the port can send to, and one it can't.
fn good() -> BACnetDestination {
    at(1)
}
fn link_address() -> BACnetDestination {
    at(0)
}

fn encoded(list: &[BACnetDestination]) -> Vec<u8> {
    let mut buf = BytesMut::new();
    encode_destination_list(&mut buf, list).unwrap();
    buf.to_vec()
}

fn framed(list: &[BACnetDestination]) -> PropertyValue {
    PropertyValue::ApplicationData(encoded(list))
}

fn list_value(list: &[BACnetDestination]) -> BACnetPropertyValue {
    BACnetPropertyValue {
        property_identifier: RECIPIENT_LIST,
        property_array_index: None,
        value: encoded(list),
        priority: None,
    }
}

fn description(text: &str) -> BACnetPropertyValue {
    let mut value = BytesMut::new();
    bacnet_encoding::primitives::encode_app_character_string(&mut value, text).unwrap();
    BACnetPropertyValue {
        property_identifier: PropertyIdentifier::DESCRIPTION,
        property_array_index: None,
        value: value.to_vec(),
        priority: None,
    }
}

fn write_property(class: ObjectIdentifier, list: &[BACnetDestination]) -> Bytes {
    let mut request = BytesMut::new();
    WritePropertyRequest {
        object_identifier: class,
        property_identifier: RECIPIENT_LIST,
        property_array_index: None,
        property_value: encoded(list),
        priority: None,
    }
    .encode(&mut request)
    .unwrap();
    request.freeze()
}

fn kept_class(instance: u32, storage: &Arc<ClassStorage>) -> NotificationClass {
    let storage = Arc::clone(storage) as Arc<dyn NotificationClassPersistence>;
    NotificationClass::with_persistence(instance, format!("NC{instance}"), storage).unwrap()
}

/// What `storage` was last given to keep as the class's list, and how many
/// saves it has made.
fn saved(storage: &ClassStorage) -> (Option<Vec<BACnetDestination>>, usize) {
    let list = storage.load_saved().and_then(|kept| kept.recipient_list);
    (list, storage.saves.load(Ordering::SeqCst))
}

/// WriteProperty, WritePropertyMultiple and AddListElement on a class that
/// saves its list. A refused list is not saved, not even to be put back.
#[tokio::test]
async fn a_refused_list_is_neither_stored_nor_saved() {
    let (mut router, link) = router_port().await;
    let storage = Arc::new(ClassStorage::default());
    let mut fixture = Fixture::new(None);
    fixture.network = Arc::new(NetworkLayer::new(link));
    let class = oid(ObjectType::NOTIFICATION_CLASS, 1);
    let object = Box::new(kept_class(1, &storage));
    fixture.db.write().await.add(object).unwrap();
    // A second class with storage of its own, which only the request of
    // several writes names, after the attempt that is refused.
    let later = Arc::new(ClassStorage::default());
    let later_class = oid(ObjectType::NOTIFICATION_CLASS, 2);
    let object = Box::new(kept_class(2, &later));
    fixture.db.write().await.add(object).unwrap();
    let write = ConfirmedServiceChoice::WRITE_PROPERTY;
    let multiple = ConfirmedServiceChoice::WRITE_PROPERTY_MULTIPLE;

    let answer = wire(&fixture, write, write_property(class, &[good()])).await;
    assert_eq!(answer, SIMPLE_ACK_WRITE);
    let kept = Some(vec![good()]);
    assert_eq!(saved(&storage), (kept.clone(), 1));

    let refused = [good(), link_address()];
    let answer = wire(&fixture, write, write_property(class, &refused)).await;
    assert_eq!(answer, [0x50, 5, 15, 0x91, 2, 0x91, 37]);
    assert_eq!(fixture.read(class, RECIPIENT_LIST).await, framed(&[good()]));
    assert_eq!(saved(&storage), (kept.clone(), 1), "WriteProperty");

    let elements = encoded(&refused);
    let request = list_request(class, RECIPIENT_LIST, None, &elements);
    let answer = wire(&fixture, ADD, request).await;
    assert_eq!(answer, change_list_error(ADD, 2, 37, 2));
    assert_eq!(fixture.read(class, RECIPIENT_LIST).await, framed(&[good()]));
    assert_eq!(saved(&storage), (kept.clone(), 1), "AddListElement");

    // The request stops at its second attempt: the first is made and saved,
    // and none after it is, on this class or on the next.
    let request = wpm(vec![
        WriteAccessSpecification {
            object_identifier: class,
            list_of_properties: vec![
                description("first"),
                list_value(&refused),
                description("third"),
            ],
        },
        WriteAccessSpecification {
            object_identifier: later_class,
            list_of_properties: vec![description("fourth")],
        },
    ]);
    let answer = wire(&fixture, multiple, request).await;
    // A WritePropertyMultiple-Error opens with the class and code.
    assert_eq!(answer[..8], [0x50, 5, 16, 0x0E, 0x91, 2, 0x91, 37]);
    assert_eq!(fixture.read(class, RECIPIENT_LIST).await, framed(&[good()]));
    assert_eq!(
        fixture.read(class, PropertyIdentifier::DESCRIPTION).await,
        PropertyValue::CharacterString("first".into())
    );
    assert_eq!(saved(&storage), (kept, 2), "WritePropertyMultiple");
    // The first class's count could miss a save that was made and put back,
    // which its writer finishes later. The second class's can't: a save asked
    // of it would be done before the request is answered.
    assert_eq!(
        fixture
            .read(later_class, PropertyIdentifier::DESCRIPTION)
            .await,
        PropertyValue::CharacterString(String::new())
    );
    assert_eq!(saved(&later), (None, 0), "the class after the refusal");

    // A recipient on the router's network, and a Device, are added.
    let request = list_request(class, RECIPIENT_LIST, None, &encoded(&[destination(4)]));
    assert_eq!(wire(&fixture, ADD, request).await, SIMPLE_ACK_ADD);
    router.stop().await.unwrap();
}

/// An AddListElement to a class that isn't there is refused for the class,
/// whether or not the port could send to the element.
#[tokio::test]
async fn an_unknown_class_is_refused_before_its_elements() {
    let (mut router, link) = router_port().await;
    let mut fixture = Fixture::new(None);
    fixture.network = Arc::new(NetworkLayer::new(link));
    let missing = oid(ObjectType::NOTIFICATION_CLASS, 99);
    for element in [good(), link_address()] {
        let request = list_request(missing, RECIPIENT_LIST, None, &encoded(&[element]));
        let answer = wire(&fixture, ADD, request).await;
        assert_eq!(answer, change_list_error(ADD, 1, 31, 0));
    }
    router.stop().await.unwrap();
}

/// CreateObject refuses an initial list as a write of it is refused, names
/// the initial value by its position, and creates nothing. On a link of its
/// own the same request creates the class.
#[tokio::test]
async fn an_initial_list_with_a_link_address_creates_nothing() {
    let create = ConfirmedServiceChoice::CREATE_OBJECT;
    let class = oid(ObjectType::NOTIFICATION_CLASS, 50);
    let request = |list: &[BACnetDestination]| {
        let mut request = BytesMut::new();
        CreateObjectRequest {
            object_specifier: ObjectSpecifier::Identifier(class),
            list_of_initial_values: vec![description("new"), list_value(list)],
        }
        .encode(&mut request)
        .unwrap();
        request.freeze()
    };
    let (mut router, link) = router_port().await;
    let mut fixture = Fixture::new(None);
    fixture.network = Arc::new(NetworkLayer::new(link));
    let refused = request(&[good(), link_address()]);
    let answer = wire(&fixture, create, refused.clone()).await;
    // A CreateObject-Error has a ChangeList-Error's members.
    assert_eq!(answer, change_list_error(create, 2, 37, 2));
    assert!(fixture.db.read().await.get(&class).is_none());

    let answer = wire(&fixture, create, request(&[good()])).await;
    assert_eq!(answer[0], 0x30, "{answer:?}");
    assert_eq!(fixture.read(class, RECIPIENT_LIST).await, framed(&[good()]));
    router.stop().await.unwrap();

    let elsewhere = Fixture::new(None);
    let answer = wire(&elsewhere, create, refused).await;
    assert_eq!(answer[0], 0x30, "{answer:?}");
}

/// `write_local` refuses the list with a text that says what to name, and
/// neither stores nor saves it.
#[tokio::test]
async fn a_local_write_is_refused_with_a_text() {
    let (mut router, link) = router_port().await;
    let storage = Arc::new(ClassStorage::default());
    let identity = bacnet_objects::DeviceIdentity::new(100, 0).unwrap();
    let mut db = ObjectDatabase::new();
    db.add(Box::new(
        DeviceObject::new(DeviceConfig {
            identity: identity.clone().with_name("Router device"),
            ..DeviceConfig::default()
        })
        .unwrap(),
    ))
    .unwrap();
    db.add(Box::new(kept_class(1, &storage))).unwrap();
    let mut server = BACnetServer::generic_builder()
        .device(identity)
        .transport(link)
        .database(db)
        .build()
        .await
        .unwrap();
    let class = oid(ObjectType::NOTIFICATION_CLASS, 1);
    let write = async |list: &[BACnetDestination]| {
        let source = crate::LocalCommandSource::ServerDevice;
        server
            .write_local(&class, RECIPIENT_LIST, None, framed(list), None, source)
            .await
    };
    write(&[good()]).await.unwrap();
    let error = write(&[good(), link_address()]).await.unwrap_err();
    assert!(
        matches!(&error, Error::InvalidConfig(why)
            if why.to_string().contains("name the recipient's network")),
        "{error:?}"
    );
    let stored = {
        let db = server.database().read().await;
        let object = db.get(&class).unwrap();
        object.read_property(RECIPIENT_LIST, None).unwrap()
    };
    assert_eq!(stored, framed(&[good()]));
    assert_eq!(saved(&storage), (Some(vec![good()]), 1));
    server.stop().await.unwrap();
    router.stop().await.unwrap();
}
