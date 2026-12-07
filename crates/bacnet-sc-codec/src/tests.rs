use super::*;

#[test]
fn function_round_trip() {
    for raw in 0x00..=0x0C {
        let f = ScFunction::from_raw(raw);
        assert_eq!(f.to_raw(), raw);
    }
    let f = ScFunction::from_raw(0x42);
    assert_eq!(f.to_raw(), 0x42);
    assert_eq!(f, ScFunction::Unknown(0x42));
}

#[test]
fn control_round_trip() {
    let ctrl = ScControl {
        has_originating_vmac: true,
        has_destination_vmac: false,
        has_dest_options: true,
        has_data_options: false,
    };
    let b = ctrl.to_byte();
    assert_eq!(b, 0x0A);
    let decoded = ScControl::from_byte(b);
    assert_eq!(decoded, ctrl);
}

#[test]
fn control_all_flags() {
    let ctrl = ScControl {
        has_originating_vmac: true,
        has_destination_vmac: true,
        has_dest_options: true,
        has_data_options: true,
    };
    assert_eq!(ctrl.to_byte(), 0x0F);
    assert_eq!(ScControl::from_byte(0x0F), ctrl);
}

#[test]
fn control_no_flags() {
    let ctrl = ScControl::default();
    assert_eq!(ctrl.to_byte(), 0x00);
}

#[test]
fn decode_rejects_reserved_control_bits() {
    // Annex AB.2.2 reserves bits 7..4 and requires them to be zero.
    for reserved_bit in [0x10, 0x20, 0x40, 0x80, 0xF0] {
        let data = [0x01, reserved_bit, 0x00, 0x01];
        assert!(decode_sc_message(&data).is_err());
    }
}

#[test]
fn encapsulated_npdu_round_trip() {
    let npdu = vec![0x01, 0x00, 0x10, 0x02];
    let msg = ScMessage {
        function: ScFunction::EncapsulatedNpdu,
        message_id: 42,
        originating_vmac: Some([0x01, 0x02, 0x03, 0x04, 0x05, 0x06]),
        destination_vmac: Some([0x0A, 0x0B, 0x0C, 0x0D, 0x0E, 0x0F]),
        dest_options: Vec::new(),
        data_options: Vec::new(),
        payload: Bytes::from(npdu.clone()),
    };

    let mut buf = BytesMut::new();
    encode_sc_message(&mut buf, &msg);

    let decoded = decode_sc_message(&buf).unwrap();
    assert_eq!(decoded.function, ScFunction::EncapsulatedNpdu);
    assert_eq!(decoded.message_id, 42);
    assert_eq!(
        decoded.originating_vmac,
        Some([0x01, 0x02, 0x03, 0x04, 0x05, 0x06])
    );
    assert_eq!(
        decoded.destination_vmac,
        Some([0x0A, 0x0B, 0x0C, 0x0D, 0x0E, 0x0F])
    );
    assert_eq!(decoded.payload, npdu);
}

#[test]
fn heartbeat_no_vmacs() {
    let msg = ScMessage {
        function: ScFunction::HeartbeatRequest,
        message_id: 1,
        originating_vmac: None,
        destination_vmac: None,
        dest_options: Vec::new(),
        data_options: Vec::new(),
        payload: Bytes::new(),
    };

    let mut buf = BytesMut::new();
    encode_sc_message(&mut buf, &msg);
    // Minimum: function(1) + control(1) + msg_id(2) = 4
    assert_eq!(buf.len(), 4);

    let decoded = decode_sc_message(&buf).unwrap();
    assert_eq!(decoded.function, ScFunction::HeartbeatRequest);
    assert_eq!(decoded.message_id, 1);
    assert!(decoded.originating_vmac.is_none());
    assert!(decoded.destination_vmac.is_none());
    assert!(decoded.payload.is_empty());
}

#[test]
fn originating_vmac_only() {
    let msg = ScMessage {
        function: ScFunction::EncapsulatedNpdu,
        message_id: 100,
        originating_vmac: Some([0xAA; 6]),
        destination_vmac: None,
        dest_options: Vec::new(),
        data_options: Vec::new(),
        payload: Bytes::from_static(&[0x01, 0x20]),
    };

    let mut buf = BytesMut::new();
    encode_sc_message(&mut buf, &msg);

    let decoded = decode_sc_message(&buf).unwrap();
    assert_eq!(decoded.originating_vmac, Some([0xAA; 6]));
    assert!(decoded.destination_vmac.is_none());
    assert_eq!(decoded.payload, vec![0x01, 0x20]);
}

#[test]
fn destination_vmac_only() {
    let msg = ScMessage {
        function: ScFunction::AddressResolution,
        message_id: 200,
        originating_vmac: None,
        destination_vmac: Some(BROADCAST_VMAC),
        dest_options: Vec::new(),
        data_options: Vec::new(),
        payload: Bytes::new(),
    };

    let mut buf = BytesMut::new();
    encode_sc_message(&mut buf, &msg);

    let decoded = decode_sc_message(&buf).unwrap();
    assert!(decoded.originating_vmac.is_none());
    assert_eq!(decoded.destination_vmac, Some(BROADCAST_VMAC));
}

#[test]
fn connect_request_round_trip() {
    let msg = ScMessage {
        function: ScFunction::ConnectRequest,
        message_id: 0xFFFF,
        originating_vmac: Some([0x01; 6]),
        destination_vmac: None,
        dest_options: Vec::new(),
        data_options: Vec::new(),
        payload: Bytes::from_static(&[0x00, 0x01]), // VMAC of requested hub
    };

    let mut buf = BytesMut::new();
    encode_sc_message(&mut buf, &msg);

    let decoded = decode_sc_message(&buf).unwrap();
    assert_eq!(decoded.function, ScFunction::ConnectRequest);
    assert_eq!(decoded.message_id, 0xFFFF);
    assert_eq!(decoded.payload, vec![0x00, 0x01]);
}

#[test]
fn decode_too_short() {
    assert!(decode_sc_message(&[0x01, 0x00]).is_err());
}

#[test]
fn decode_truncated_originating_vmac() {
    // Has originating VMAC flag (bit 3) but only 2 bytes after header
    let data = [0x01, 0x08, 0x00, 0x01, 0xAA, 0xBB];
    assert!(decode_sc_message(&data).is_err());
}

#[test]
fn decode_truncated_destination_vmac() {
    // Has destination VMAC flag (bit 2) but only 2 bytes after header
    let data = [0x01, 0x04, 0x00, 0x01, 0xAA, 0xBB];
    assert!(decode_sc_message(&data).is_err());
}

#[test]
fn wire_format_check() {
    // No VMACs — control byte should be 0x00 (no flags set).
    let msg = ScMessage {
        function: ScFunction::EncapsulatedNpdu,
        message_id: 0x0042,
        originating_vmac: None,
        destination_vmac: None,
        dest_options: Vec::new(),
        data_options: Vec::new(),
        payload: Bytes::from_static(&[0x01, 0x00]),
    };

    let mut buf = BytesMut::new();
    encode_sc_message(&mut buf, &msg);

    assert_eq!(buf[0], 0x01); // EncapsulatedNpdu
    assert_eq!(buf[1], 0x00); // no flags
    assert_eq!(buf[2], 0x00); // msg_id high
    assert_eq!(buf[3], 0x42); // msg_id low
    assert_eq!(&buf[4..], &[0x01, 0x00]); // payload
}

#[test]
fn wire_format_check_both_vmacs() {
    // Both VMACs present: bits 3 (originating) + 2 (destination) = 0x0C.
    let orig = [0x01, 0x02, 0x03, 0x04, 0x05, 0x06];
    let dest = [0x0A, 0x0B, 0x0C, 0x0D, 0x0E, 0x0F];
    let msg = ScMessage {
        function: ScFunction::EncapsulatedNpdu,
        message_id: 0x0001,
        originating_vmac: Some(orig),
        destination_vmac: Some(dest),
        dest_options: Vec::new(),
        data_options: Vec::new(),
        payload: Bytes::from_static(&[0xFF]),
    };

    let mut buf = BytesMut::new();
    encode_sc_message(&mut buf, &msg);

    assert_eq!(buf[0], 0x01); // EncapsulatedNpdu
    assert_eq!(buf[1], 0x0C);
    assert_eq!(buf[2], 0x00); // msg_id high
    assert_eq!(buf[3], 0x01); // msg_id low
    assert_eq!(&buf[4..10], &orig);
    assert_eq!(&buf[10..16], &dest);
    assert_eq!(&buf[16..], &[0xFF]); // payload
}

#[test]
fn sc_options_round_trip() {
    let msg = ScMessage {
        function: ScFunction::EncapsulatedNpdu,
        message_id: 42,
        originating_vmac: Some([0x01; 6]),
        destination_vmac: Some([0x02; 6]),
        dest_options: vec![ScOption {
            option_type: 1,
            must_understand: false,
            data: vec![0xAA, 0xBB],
        }],
        data_options: vec![ScOption {
            option_type: 2,
            must_understand: false,
            data: vec![0xCC],
        }],
        payload: Bytes::from_static(&[0x01, 0x00]),
    };
    let mut buf = BytesMut::new();
    encode_sc_message(&mut buf, &msg);
    let decoded = decode_sc_message(&buf).unwrap();
    assert_eq!(decoded.dest_options, msg.dest_options);
    assert_eq!(decoded.data_options, msg.data_options);
    assert_eq!(decoded.payload, msg.payload);
}

#[test]
fn sc_options_empty_round_trip() {
    let msg = ScMessage {
        function: ScFunction::EncapsulatedNpdu,
        message_id: 1,
        originating_vmac: None,
        destination_vmac: None,
        dest_options: Vec::new(),
        data_options: Vec::new(),
        payload: Bytes::from_static(&[0x01, 0x00]),
    };
    let mut buf = BytesMut::new();
    encode_sc_message(&mut buf, &msg);
    let decoded = decode_sc_message(&buf).unwrap();
    assert!(decoded.dest_options.is_empty());
    assert!(decoded.data_options.is_empty());
}

#[test]
fn sc_options_multiple_chained() {
    let msg = ScMessage {
        function: ScFunction::EncapsulatedNpdu,
        message_id: 99,
        originating_vmac: Some([0x01; 6]),
        destination_vmac: None,
        dest_options: vec![
            ScOption {
                option_type: 1,
                must_understand: false,
                data: vec![0x10],
            },
            ScOption {
                option_type: 2,
                must_understand: true,
                data: vec![0x20, 0x21],
            },
        ],
        data_options: Vec::new(),
        payload: Bytes::from_static(&[0xFF]),
    };
    let mut buf = BytesMut::new();
    encode_sc_message(&mut buf, &msg);
    let decoded = decode_sc_message(&buf).unwrap();
    assert_eq!(decoded.dest_options.len(), 2);
    assert_eq!(decoded.dest_options[0].option_type, 1);
    assert!(!decoded.dest_options[0].must_understand);
    assert_eq!(decoded.dest_options[1].option_type, 2);
    assert!(decoded.dest_options[1].must_understand);
}

#[test]
fn sc_options_decode_marker_fields_and_payload_split() {
    // AB.2.17 shows destination options first, then data options, then payload.
    let mut data = Vec::new();
    data.extend_from_slice(&[
        0x01, // Encapsulated-NPDU
        0x07, // destination VMAC, destination options, and data options present
        0xB5, 0xEC, // message ID
        0x92, 0x7B, 0xF7, 0x1A, 0x96, 0xA2, // destination VMAC
        0xBF, // more + data + proprietary option 31
        0x00, 0x07, // destination option length
        0x02, 0x2B, 0xBA, 0xC5, 0xEC, 0xC0, 0x99, 0x3F, // last + data + proprietary option 31
        0x00, 0x03, // destination option length
        0x03, 0x09, 0x39, 0x01, // last data option, secure path, no data
        0x01, 0x04, 0x00, // payload
    ]);

    let decoded = decode_sc_message(&data).unwrap();
    assert_eq!(decoded.function, ScFunction::EncapsulatedNpdu);
    assert_eq!(decoded.message_id, 0xB5EC);
    assert!(decoded.originating_vmac.is_none());
    assert_eq!(
        decoded.destination_vmac,
        Some([0x92, 0x7B, 0xF7, 0x1A, 0x96, 0xA2])
    );
    assert_eq!(decoded.dest_options.len(), 2);
    assert_eq!(decoded.dest_options[0].option_type, 31);
    assert!(!decoded.dest_options[0].must_understand);
    assert_eq!(
        decoded.dest_options[0].data,
        vec![0x02, 0x2B, 0xBA, 0xC5, 0xEC, 0xC0, 0x99]
    );
    assert_eq!(decoded.dest_options[1].option_type, 31);
    assert!(!decoded.dest_options[1].must_understand);
    assert_eq!(decoded.dest_options[1].data, vec![0x03, 0x09, 0x39]);
    assert_eq!(decoded.data_options.len(), 1);
    assert_eq!(decoded.data_options[0].option_type, 1);
    assert!(decoded.data_options[0].data.is_empty());
    assert_eq!(decoded.payload, Bytes::from_static(&[0x01, 0x04, 0x00]));
}

#[test]
fn sc_options_reject_option_type_zero() {
    // AB.2.3 defines Header Option Type values as 1..31.
    let data = [0x01, 0x02, 0x00, 0x01, 0x00];
    assert!(decode_sc_message(&data).is_err());
}

#[test]
fn sc_options_reject_option_count_exhaustion() {
    let option = ScOption {
        option_type: 1,
        must_understand: false,
        data: Vec::new(),
    };
    let msg = ScMessage {
        function: ScFunction::EncapsulatedNpdu,
        message_id: 1,
        originating_vmac: None,
        destination_vmac: None,
        dest_options: vec![option.clone(); 64],
        data_options: Vec::new(),
        payload: Bytes::new(),
    };
    let mut buf = BytesMut::new();
    encode_sc_message(&mut buf, &msg);
    let decoded = decode_sc_message(&buf).unwrap();
    assert_eq!(decoded.dest_options.len(), 64);

    let mut too_many = msg;
    too_many.dest_options.push(option);
    let mut buf = BytesMut::new();
    encode_sc_message(&mut buf, &too_many);
    assert!(decode_sc_message(&buf).is_err());
}

#[test]
fn sc_options_reject_truncated_length_and_data() {
    let length_missing = [0x01, 0x02, 0x00, 0x01, 0x21, 0x00];
    assert!(decode_sc_message(&length_missing).is_err());

    let data_missing = [0x01, 0x02, 0x00, 0x01, 0x21, 0x00, 0x02, 0xAA];
    assert!(decode_sc_message(&data_missing).is_err());
}

#[test]
fn sc_options_reject_unterminated_chain() {
    let data = [0x01, 0x02, 0x00, 0x01, 0x81];
    assert!(decode_sc_message(&data).is_err());
}

/// The error a decode refused its input with, which must be a decoding
/// error.
fn refusal<T: core::fmt::Debug>(result: Result<T, Error>) -> bacnet_types::error::DecodeError {
    match result {
        Err(Error::Decoding(refused)) => refused,
        other => panic!("not a decoding error: {other:?}"),
    }
}

/// Each fault is refused at the offset where it was found, with the same
/// error as before the decoder read without unchecked indexes (#2916).
#[test]
fn refusals_keep_their_offsets() {
    use bacnet_types::error::{DecodeError, DecodingKind};
    let cases: [(&[u8], usize, &str); 9] = [
        (&[0x01, 0x00, 0x00], 0, "BACnet/SC message too short"),
        (
            &[0x01, 0x10, 0x00, 0x01],
            1,
            "reserved BACnet/SC control bits set",
        ),
        (
            &[0x01, 0x08, 0x00, 0x01, 1, 2, 3, 4, 5],
            4,
            "truncated originating VMAC",
        ),
        (
            &[0x01, 0x0C, 0x00, 0x01, 1, 2, 3, 4, 5, 6, 1, 2, 3],
            10,
            "truncated destination VMAC",
        ),
        (&[0x01, 0x02, 0x00, 0x01], 4, "SC option truncated"),
        (&[0x01, 0x02, 0x00, 0x01, 0x81], 5, "SC option truncated"),
        (
            &[0x01, 0x02, 0x00, 0x01, 0x00],
            4,
            "invalid SC option type 0",
        ),
        (
            &[0x01, 0x02, 0x00, 0x01, 0x21, 0x00],
            5,
            "SC option length truncated",
        ),
        (
            &[0x01, 0x02, 0x00, 0x01, 0x21, 0x00, 0x03, 0xAA],
            7,
            "SC option data truncated",
        ),
    ];
    for (data, offset, label) in cases {
        assert_eq!(
            refusal(decode_sc_message(data)),
            DecodeError::new(DecodingKind::InvalidEncoding, offset, label),
            "{data:02x?}"
        );
    }

    let results: [(&[u8], usize, &str); 4] = [
        (&[], 0, "BVLC-Result payload too short"),
        (&[0x06], 0, "BVLC-Result payload too short"),
        (
            &[0x06, 0x01, 0x00, 0x00, 0x07, 0x01],
            2,
            "BVLC-Result NAK payload too short",
        ),
        (
            &[0x06, 0x01, 0x00, 0x00, 0x07, 0x01, 0x11, 0xFF],
            7,
            "BVLC-Result error details are not UTF-8",
        ),
    ];
    for (payload, offset, label) in results {
        let msg = ScMessage {
            function: ScFunction::Result,
            message_id: 1,
            originating_vmac: None,
            destination_vmac: None,
            dest_options: Vec::new(),
            data_options: Vec::new(),
            payload: Bytes::copy_from_slice(payload),
        };
        assert_eq!(
            refusal(decode_sc_bvlc_result(&msg)),
            DecodeError::new(DecodingKind::InvalidEncoding, offset, label),
            "{payload:02x?}"
        );
    }
}
