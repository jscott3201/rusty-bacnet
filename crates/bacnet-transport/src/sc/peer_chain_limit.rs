//! How many certificates a BACnet/SC peer may present in one TLS handshake
//! (#2891). The type builds without `sc-tls`, as the typed refusal that
//! names it does; the check itself is in `sc_tls::chain_limit`.

use std::fmt;

use bacnet_types::error::{Error, Refusal};

/// The most certificates a BACnet/SC peer may present in one TLS handshake:
/// its leaf and every certificate it sends after the leaf, counted as
/// presented (#2891).
///
/// One setting covers both ends of every connection. A hub and a direct
/// listener refuse a client that presents more; a node refuses a hub or a
/// direct peer it dials that presents more. The count is taken in a wrapper
/// around the TLS library's own certificate verifier, before that verifier
/// runs; the wrapper decides on the count alone, and a chain within the
/// limit then gets every check the verifier always made. A refused chain
/// ends the handshake there, so no session is stored for it.
///
/// The default is 4: a BACnet/SC site chain is 2 or 3 certificates. It can
/// be set from [`MIN`](Self::MIN) to [`MAX`](Self::MAX); no value turns the
/// check off.
///
/// This bounds how many certificates, not how many bytes. The TLS library
/// (rustls 0.23) takes a Certificate message of up to 64 KiB less one byte,
/// a limit fixed in the library with no setting, and a few large
/// certificates within the count can still come close to it.
///
/// ```
/// use bacnet_transport::sc::ScPeerChainLimit;
/// assert_eq!(ScPeerChainLimit::default().get(), 4);
/// assert_eq!(ScPeerChainLimit::new(3).unwrap().get(), 3);
/// // Out of range is an error, never raised or lowered to fit.
/// assert!(ScPeerChainLimit::new(0).is_err());
/// assert!(ScPeerChainLimit::new(17).is_err());
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ScPeerChainLimit(u8);

impl ScPeerChainLimit {
    /// The smallest limit: the leaf alone.
    pub const MIN: usize = 1;
    /// The largest limit.
    pub const MAX: usize = 16;
    /// The default limit, 4 certificates.
    pub const DEFAULT: Self = Self(4);

    /// A limit of `count` certificates, the leaf included. A count outside
    /// [`MIN`](Self::MIN) to [`MAX`](Self::MAX) is
    /// [`Error::InvalidConfig`], naming the range and the count.
    pub fn new(count: usize) -> Result<Self, Error> {
        match u8::try_from(count) {
            Ok(value) if (Self::MIN..=Self::MAX).contains(&count) => Ok(Self(value)),
            _ => Err(Error::InvalidConfig(
                Refusal::new(
                    "the BACnet/SC peer chain limit must be from 1 to 16 certificates, got {}",
                )
                .with_value(u64::try_from(count).unwrap_or(u64::MAX)),
            )),
        }
    }

    /// The limit, in certificates.
    pub const fn get(self) -> usize {
        self.0 as usize
    }
}

impl Default for ScPeerChainLimit {
    fn default() -> Self {
        Self::DEFAULT
    }
}

impl fmt::Display for ScPeerChainLimit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_range_is_one_to_sixteen_and_nothing_outside_is_taken() {
        assert_eq!(ScPeerChainLimit::default(), ScPeerChainLimit::DEFAULT);
        assert_eq!(ScPeerChainLimit::DEFAULT.get(), 4);
        for count in [1, 2, 4, 15, 16] {
            assert_eq!(ScPeerChainLimit::new(count).unwrap().get(), count);
        }
        for count in [0, 17, 255, 256, 257, usize::MAX] {
            let Err(Error::InvalidConfig(refusal)) = ScPeerChainLimit::new(count) else {
                panic!("{count} was taken");
            };
            assert_eq!(
                refusal.to_string(),
                format!(
                    "the BACnet/SC peer chain limit must be from 1 to 16 certificates, got {count}"
                )
            );
        }
        assert_eq!(ScPeerChainLimit::new(7).unwrap().to_string(), "7");
    }
}
