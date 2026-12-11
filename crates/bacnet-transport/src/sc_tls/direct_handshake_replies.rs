//! The direct listener's answers to a Connect-Request: the Connect-Accept,
//! and the NAK for a request its membership registry refused.

use bacnet_types::enums::{ErrorClass, ErrorCode};
use bytes::Bytes;

use super::DirectAcceptConfig;
use crate::sc::direct_membership::Refusal;
use crate::sc_frame::{ScFunction, ScMessage};

pub(super) fn build_connect_accept(message_id: u16, config: &DirectAcceptConfig) -> ScMessage {
    let mut payload = Vec::with_capacity(26);
    payload.extend_from_slice(&config.local_vmac);
    payload.extend_from_slice(&config.device_uuid);
    payload.extend_from_slice(&config.max_bvlc_length.to_be_bytes());
    payload.extend_from_slice(&config.max_apdu_length.to_be_bytes());
    ScMessage {
        function: ScFunction::ConnectAccept,
        message_id,
        originating_vmac: None,
        destination_vmac: None,
        dest_options: Vec::new(),
        data_options: Vec::new(),
        payload: Bytes::from(payload),
    }
}

/// The error the NAK for `refusal` carries.
pub(super) fn refusal_error(refusal: Refusal) -> (ErrorClass, ErrorCode) {
    match refusal {
        Refusal::DuplicateVmac | Refusal::OtherHolder => {
            (ErrorClass::COMMUNICATION, ErrorCode::NODE_DUPLICATE_VMAC)
        }
        Refusal::Resources | Refusal::Busy => (ErrorClass::RESOURCES, ErrorCode::OTHER),
    }
}

pub(super) fn admission_nak(message_id: u16, refusal: Refusal) -> ScMessage {
    let (class, code) = refusal_error(refusal);
    let class = class.to_raw().to_be_bytes();
    let code = code.to_raw().to_be_bytes();
    ScMessage {
        function: ScFunction::Result,
        message_id,
        originating_vmac: None,
        destination_vmac: None,
        dest_options: Vec::new(),
        data_options: Vec::new(),
        payload: Bytes::from(vec![
            ScFunction::ConnectRequest.to_raw(),
            0x01,
            0x00,
            class[0],
            class[1],
            code[0],
            code[1],
        ]),
    }
}
