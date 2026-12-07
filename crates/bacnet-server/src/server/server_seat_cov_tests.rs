//! A confirmed COV notification that reaches a server on a node's seat
//! (#3029): one comes only while no client is attached, and a server whose
//! Device lists the client's services answers it as a client with its
//! default policy would.
use super::node_tests::{from_peer, seated_builder};
use super::tests::answered;
use super::*;
use bacnet_services::cov_multiple::{CovNotificationItem, CovNotificationValue};
use bacnet_types::enums::RejectReason;

const SINGLE: ConfirmedServiceChoice = ConfirmedServiceChoice::CONFIRMED_COV_NOTIFICATION;
const MULTIPLE: ConfirmedServiceChoice =
    ConfirmedServiceChoice::CONFIRMED_COV_NOTIFICATION_MULTIPLE;

/// A notification of `service`'s form from Device 100 about AV-1's
/// Present_Value, for a subscription nobody on the node made.
fn notification(service: ConfirmedServiceChoice) -> Vec<u8> {
    let device = ObjectIdentifier::new(ObjectType::DEVICE, 100).unwrap();
    let object = ObjectIdentifier::new(ObjectType::ANALOG_VALUE, 1).unwrap();
    let pv = PropertyIdentifier::PRESENT_VALUE;
    let value = vec![0x44, 0x3f, 0x80, 0x00, 0x00];
    let mut octets = BytesMut::new();
    if service == MULTIPLE {
        CovNotificationMultipleRequest {
            subscriber_process_identifier: 3,
            initiating_device_identifier: device,
            time_remaining: 60,
            timestamp: None,
            list_of_cov_notifications: vec![CovNotificationItem {
                monitored_object_identifier: object,
                list_of_values: vec![CovNotificationValue {
                    property_identifier: pv,
                    property_array_index: None,
                    value,
                    time_of_change: None,
                }],
            }],
        }
        .encode(&mut octets)
        .unwrap();
    } else {
        CovNotificationRequest {
            subscriber_process_identifier: 3,
            initiating_device_identifier: device,
            monitored_object_identifier: object,
            time_remaining: 60,
            list_of_values: vec![BACnetPropertyValue {
                property_identifier: pv,
                property_array_index: None,
                value,
                priority: None,
            }],
        }
        .encode(&mut octets)
        .unwrap();
    }
    octets.to_vec()
}

/// Send `request` of `service` under `invoke_id`, and the node's answer to
/// it once it has gone out: the `count`th answer to the peer.
async fn answer(
    node: &super::tests::Node,
    invoke_id: u8,
    service: ConfirmedServiceChoice,
    request: &[u8],
    count: usize,
) -> Apdu {
    let received = from_peer(invoke_id, service, request);
    node.inbound.send(received).await.unwrap();
    let replies = answered(&node.sent, count).await;
    assert_eq!(replies.len(), count, "{replies:?}");
    replies.last().cloned().unwrap()
}

/// On a node with a client role and no client attached, the server
/// acknowledges a confirmed COV notification of either form, counts it and
/// drops it. One that doesn't decode draws the Reject the client gives the
/// same octets (its own tests pin these reasons), and isn't counted.
#[tokio::test(start_paused = true)]
async fn a_node_server_acknowledges_the_cov_notifications_no_client_took() {
    let (node, builder) = seated_builder(true).await;
    let _server = builder.build().await.unwrap();
    let mut count = 0;
    for (invoke_id, service) in [(1, SINGLE), (2, MULTIPLE)] {
        count += 1;
        let ack = Apdu::SimpleAck(SimpleAck {
            invoke_id,
            service_choice: service,
        });
        let answered = answer(&node, invoke_id, service, &notification(service), count).await;
        assert_eq!(answered, ack);
    }
    let counters = node.ingress.server_seat_counters();
    assert_eq!(counters.unclaimed_cov_notifications, 2, "{counters:?}");
    assert_eq!(counters.apdus, 2, "{counters:?}");

    let missing = RejectReason::MISSING_REQUIRED_PARAMETER;
    let cases: [(&[u8], RejectReason); 3] = [
        // Nothing, and a request cut short after its first member.
        (&[], missing),
        (&[0x09, 0x22], missing),
        // A device identifier three octets long.
        (
            &[0x09, 0x22, 0x1B, 0x02, 0x00, 0x64],
            RejectReason::INVALID_DATA_ENCODING,
        ),
    ];
    let mut invoke_id = 10;
    for service in [SINGLE, MULTIPLE] {
        for (request, reject_reason) in cases {
            count += 1;
            invoke_id += 1;
            let reject = Apdu::Reject(RejectPdu {
                invoke_id,
                reject_reason,
            });
            let answered = answer(&node, invoke_id, service, request, count).await;
            assert_eq!(answered, reject, "{service:?} {request:02x?}");
        }
    }
    let counters = node.ingress.server_seat_counters();
    assert_eq!(counters.unclaimed_cov_notifications, 2, "{counters:?}");
}

/// A server with no client role beside it lists neither service, and
/// rejects both as services it doesn't execute.
#[tokio::test(start_paused = true)]
async fn a_server_with_no_client_role_rejects_the_cov_notifications() {
    let (node, builder) = seated_builder(false).await;
    let _server = builder.build().await.unwrap();
    for (invoke_id, service) in [(1, SINGLE), (2, MULTIPLE)] {
        let reject = Apdu::Reject(RejectPdu {
            invoke_id,
            reject_reason: RejectReason::UNRECOGNIZED_SERVICE,
        });
        let request = notification(service);
        let answered = answer(&node, invoke_id, service, &request, usize::from(invoke_id)).await;
        assert_eq!(answered, reject);
    }
    let counters = node.ingress.server_seat_counters();
    assert_eq!(counters.unclaimed_cov_notifications, 0, "{counters:?}");
}
