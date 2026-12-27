//! Typed reads whose answer comes in segments from a server that waits for
//! each acknowledgement: what the segments carry is decoded and checked as
//! an answer in one APDU is.

use bacnet_encoding::apdu::{Apdu, ComplexAck};
use bacnet_encoding::constructed::encode_log_record;
use bacnet_encoding::primitives::encode_app_octet_string;
use bacnet_services::file::{AtomicReadFileAck, FileAccessMethod, FileReadAckMethod};
use bacnet_services::read_range::{RangeSpec, ReadRangeAck, ReadRangeRequest, ReadRangeValidation};
use bacnet_transport::loopback::LoopbackTransport;
use bacnet_transport::port::{ReceivedNpdu, TransportPort};
use bacnet_types::constructed::{BACnetLogRecord, LogDatum};
use bacnet_types::enums::{ConfirmedServiceChoice, ObjectType, PropertyIdentifier};
use bacnet_types::error::ReadRangeViolation;
use bacnet_types::primitives::{Date, ObjectIdentifier, Time};
use bytes::{Bytes, BytesMut};
use tokio::sync::mpsc;

use crate::client::segmented_receive_lifecycle_tests::{
    CLIENT_MAC, SERVER_MAC, expect_segment_ack, recv_apdu, send_to_client,
};
use crate::client::{BACnetClient, ClientConfig};

async fn start() -> (
    BACnetClient<LoopbackTransport>,
    LoopbackTransport,
    mpsc::Receiver<ReceivedNpdu>,
) {
    let (transport, mut server) = LoopbackTransport::pair(CLIENT_MAC.to_vec(), SERVER_MAC.to_vec());
    let rx = server.start().await.unwrap();
    let client = BACnetClient::start(ClientConfig::default(), transport)
        .await
        .unwrap();
    (client, server, rx)
}

fn octets() -> Vec<u8> {
    (0..=255).cycle().take(1_800).collect()
}

/// Answers the one request with `payload` in four segments and a window of
/// two, each window sent once the one before it is acknowledged.
async fn send_windowed_response(
    server: LoopbackTransport,
    mut rx: mpsc::Receiver<ReceivedNpdu>,
    service: ConfirmedServiceChoice,
    payload: BytesMut,
) {
    let Apdu::ConfirmedRequest(request) = recv_apdu(&mut rx, "confirmed request").await else {
        panic!("expected a confirmed request");
    };
    assert_eq!(request.service_choice, service);
    assert!(request.segmented_response_accepted);
    assert!(request.max_apdu_length >= 485);

    let segments = payload.chunks(480);
    assert_eq!(segments.len(), 4);
    for (seq, data) in (0u8..).zip(segments) {
        send_to_client(
            &server,
            &Apdu::ComplexAck(ComplexAck {
                segmented: true,
                more_follows: seq < 3,
                invoke_id: request.invoke_id,
                sequence_number: Some(seq),
                proposed_window_size: Some(2),
                service_choice: service,
                service_ack: Bytes::copy_from_slice(data),
            }),
        )
        .await;
        // The first segment alone, a window of two, and the final one.
        if matches!(seq, 0 | 2 | 3) {
            expect_segment_ack(&mut rx, request.invoke_id, seq).await;
        }
    }
}

/// A trend page whose first record has sequence number 0, which no record
/// may have: the lenient read keeps the record whole and names the fault.
#[tokio::test(start_paused = true)]
async fn read_range_preserves_segmented_trend_page_with_sequence_zero() {
    let (client, server, rx) = start().await;
    let request = ReadRangeRequest {
        object_identifier: ObjectIdentifier::new(ObjectType::TREND_LOG, 1).unwrap(),
        property_identifier: PropertyIdentifier::LOG_BUFFER,
        property_array_index: None,
        range: Some(RangeSpec::BySequenceNumber {
            reference_seq: 0,
            count: 2,
        }),
    };
    let mut datum = BytesMut::new();
    encode_app_octet_string(&mut datum, &octets());
    let record = BACnetLogRecord {
        date: Date {
            year: 126,
            month: 11,
            day: 24,
            day_of_week: 2,
        },
        time: Time {
            hour: 12,
            minute: 0,
            second: 0,
            hundredths: 0,
        },
        log_datum: LogDatum::AnyValue(datum.to_vec()),
        status_flags: None,
    };
    let mut item_data = BytesMut::new();
    encode_log_record(&record, &mut item_data).unwrap();
    let expected = ReadRangeAck {
        object_identifier: request.object_identifier,
        property_identifier: request.property_identifier,
        property_array_index: None,
        result_flags: (true, false, true),
        item_count: 1,
        item_data: item_data.to_vec(),
        first_sequence_number: Some(0),
    };
    let mut payload = BytesMut::new();
    expected.encode(&mut payload);
    let (result, ()) = tokio::join!(
        client.read_range_with(SERVER_MAC, &request, ReadRangeValidation::Lenient),
        send_windowed_response(server, rx, ConfirmedServiceChoice::READ_RANGE, payload)
    );
    let reply = result.unwrap();
    assert_eq!(
        reply.violations,
        [ReadRangeViolation::ZeroFirstSequenceNumber]
    );
    assert_eq!(reply.ack.result_flags, expected.result_flags);
    assert_eq!(reply.ack.first_sequence_number, Some(0));
    assert_eq!(reply.ack.item_count, 1);
    assert_eq!(reply.ack.item_data, expected.item_data);
    assert_eq!(reply.ack.trend_log_records().unwrap(), [record]);
    client.stop().await.unwrap();
}

/// The last part of a file, shorter than what was asked for.
#[tokio::test(start_paused = true)]
async fn atomic_read_file_decodes_segmented_final_stream_window() {
    let (client, server, rx) = start().await;
    let file = ObjectIdentifier::new(ObjectType::FILE, 1).unwrap();
    let window = FileAccessMethod::Stream {
        file_start_position: 3_072,
        requested_octet_count: 2_048,
    };
    let expected = AtomicReadFileAck {
        end_of_file: true,
        access: FileReadAckMethod::Stream {
            file_start_position: 3_072,
            file_data: octets(),
        },
    };
    let mut payload = BytesMut::new();
    expected.encode(&mut payload);
    let service = ConfirmedServiceChoice::ATOMIC_READ_FILE;
    let (result, ()) = tokio::join!(
        client.atomic_read_file_decoded(SERVER_MAC, file, window),
        send_windowed_response(server, rx, service, payload)
    );
    assert_eq!(result.unwrap(), expected);
    client.stop().await.unwrap();
}
