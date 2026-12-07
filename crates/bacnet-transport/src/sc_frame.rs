//! The BACnet/SC BVLC message codec (Annex AB.2).
//!
//! All of it lives in [`bacnet_sc_codec`]. This module re-exports that
//! crate's message types, functions and constants under the names they have
//! there, so a crate that depends on the transport can build and read
//! BACnet/SC messages without depending on the codec too. The receive
//! admission checks (the codec's hidden `admission` module, not a stable
//! API) are for this crate's node and hub, and are not re-exported.

pub use bacnet_sc_codec::{
    BACNET_SC_DIRECT_SUBPROTOCOL, BACNET_SC_HUB_SUBPROTOCOL, BROADCAST_VMAC, ScBvlcResult,
    ScControl, ScFunction, ScMessage, ScOption, UNKNOWN_VMAC, Vmac, decode_sc_bvlc_result,
    decode_sc_message, encode_sc_message, is_broadcast_vmac, is_valid_random48_vmac,
};

#[cfg(feature = "sc-tls")]
pub(crate) use bacnet_sc_codec::admission::validate_connect_request;
pub(crate) use bacnet_sc_codec::admission::{
    ControlRecipient, address_resolution_message_error, advertisement_message_error,
    connect_message_error, control_envelope_error, first_must_understand_destination_option_marker,
    is_valid_wss_uri, missing_npdu_payload, proprietary_message_error, validate_control,
};
#[cfg(test)]
pub(crate) use bacnet_sc_codec::{connect_test_support, heartbeat_test_support};
