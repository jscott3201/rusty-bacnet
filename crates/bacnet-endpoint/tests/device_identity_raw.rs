//! Raw Device declarations remain distinct from Confirmed-Request header codes.
use bacnet_encoding::{
    apdu::{Apdu, ComplexAck, decode_apdu, encode_apdu},
    npdu::{Npdu, decode_npdu, encode_npdu},
};
use bacnet_endpoint::DeviceIdentity;
use bacnet_endpoint::{Node, read_only_server};
use bacnet_services::read_property::{ReadPropertyACK, ReadPropertyRequest};
use bacnet_test_support::bounded_for;
use bacnet_transport::link::Prebuilt;
use bacnet_transport::{loopback::LoopbackTransport, port::TransportPort};
use bacnet_types::{
    enums::{ConfirmedServiceChoice, ObjectType, PropertyIdentifier as P},
    primitives::{ObjectIdentifier, PropertyValue},
};
use bytes::BytesMut;
use std::time::Duration;

/// How long the read may take (#2917): under the client's 6 s APDU
/// timeout, since the peer answers whichever request frame comes first and
/// would answer a resend too.
const UNDER_THE_APDU_TIMEOUT: Duration = Duration::from_secs(3);

#[tokio::test]
async fn raw_identity_1474_floors_only_the_endpoint_request_header() {
    let identity = DeviceIdentity::new(1720, 42)
        .unwrap()
        .with_max_apdu(1474)
        .unwrap();
    assert_eq!(
        bacnet_endpoint::identity::client_config(&identity).max_apdu_length,
        1024
    );
    let (transport, mut peer) = LoopbackTransport::pair(vec![1], vec![2]);
    let mut incoming = peer.start().await.unwrap();
    let mut session = Node::builder(Prebuilt::new(transport))
        .device(identity)
        .server(read_only_server())
        .build()
        .await
        .unwrap();
    session.start().await.unwrap();
    assert_eq!(session.identity().unwrap().max_apdu_length(), 1474);
    session.broadcast_i_am().await.unwrap();
    let iam = incoming.recv().await.unwrap();
    let Apdu::UnconfirmedRequest(iam) =
        decode_apdu(decode_npdu(iam.npdu).unwrap().payload).unwrap()
    else {
        panic!("I-Am expected")
    };
    assert_eq!(
        bacnet_services::who_is::IAmRequest::decode(&iam.service_request)
            .unwrap()
            .max_apdu_length,
        1474
    );
    let oid = ObjectIdentifier::new(ObjectType::DEVICE, 22).unwrap();
    let client = session.client().unwrap();
    let response = async {
        let incoming = incoming.recv().await.unwrap();
        let Apdu::ConfirmedRequest(request) =
            decode_apdu(decode_npdu(incoming.npdu).unwrap().payload).unwrap()
        else {
            panic!("request")
        };
        assert_eq!(request.max_apdu_length, 1024);
        let request_data = ReadPropertyRequest::decode(&request.service_request).unwrap();
        assert_eq!(request_data.object_identifier, oid);
        let mut value = BytesMut::new();
        bacnet_encoding::primitives::encode_property_value(
            &mut value,
            &PropertyValue::Unsigned(17),
        )
        .unwrap();
        let mut service = BytesMut::new();
        ReadPropertyACK {
            object_identifier: oid,
            property_identifier: P::VENDOR_IDENTIFIER,
            property_array_index: None,
            property_value: value.to_vec(),
        }
        .encode(&mut service)
        .unwrap();
        let mut apdu = BytesMut::new();
        encode_apdu(
            &mut apdu,
            &Apdu::ComplexAck(ComplexAck {
                segmented: false,
                more_follows: false,
                invoke_id: request.invoke_id,
                sequence_number: None,
                proposed_window_size: None,
                service_choice: ConfirmedServiceChoice::READ_PROPERTY,
                service_ack: service.freeze(),
            }),
        )
        .unwrap();
        let mut npdu = BytesMut::new();
        encode_npdu(
            &mut npdu,
            &Npdu {
                payload: apdu.freeze(),
                ..Default::default()
            },
        )
        .unwrap();
        peer.send_unicast(&npdu, &[1]).await.unwrap();
    };
    let (read, ()) = bounded_for(UNDER_THE_APDU_TIMEOUT, async {
        tokio::join!(
            client.read_property(&[2], oid, P::VENDOR_IDENTIFIER, None),
            response
        )
    })
    .await;
    assert_eq!(read.unwrap().property_value, [0x21, 17]);
    session.stop().await.unwrap();
    peer.stop().await.unwrap();
}
