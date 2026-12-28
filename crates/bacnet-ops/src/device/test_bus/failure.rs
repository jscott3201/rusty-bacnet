//! How a device of the test links fails a request, and which requests ask it
//! its name (#2833).

use bacnet_types::enums::{AbortReason, ErrorClass, ErrorCode, RejectReason};

/// Device,4194303 as a context-tagged object identifier in a request.
const WILDCARD_DEVICE: [u8; 5] = [0x0C, 0x02, 0x3F, 0xFF, 0xFF];

/// Whether the confirmed request `apdu` asks a device which instance it is,
/// alone or among others, by the wildcard instance.
pub(crate) fn asks_name(apdu: &[u8]) -> bool {
    apdu.windows(5).any(|bytes| bytes == WILDCARD_DEVICE)
}

/// An answer that fails a whole request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Failure {
    Error(ErrorClass, ErrorCode),
    Reject(RejectReason),
    /// From the server.
    Abort(AbortReason),
}

impl Failure {
    /// The device has no object by the wildcard instance.
    pub(crate) const UNKNOWN_OBJECT: Self =
        Self::Error(ErrorClass::OBJECT, ErrorCode::UNKNOWN_OBJECT);

    /// The device is short of resources for now.
    pub(crate) const BUSY: Self = Self::Abort(AbortReason::OUT_OF_RESOURCES);

    /// The APDU that fails the request `invoke` of `service` so.
    pub(crate) fn apdu(self, invoke: u8, service: u8) -> Vec<u8> {
        match self {
            Self::Error(class, code) => {
                let class = u8::try_from(class.to_raw()).unwrap();
                let code = u8::try_from(code.to_raw()).unwrap();
                vec![0x50, invoke, service, 0x91, class, 0x91, code]
            }
            Self::Reject(reason) => vec![0x60, invoke, reason.to_raw()],
            Self::Abort(reason) => vec![0x71, invoke, reason.to_raw()],
        }
    }
}
