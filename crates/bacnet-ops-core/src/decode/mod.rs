//! Offline frame summaries shared by Python, the CLI and the MCP server.
//!
//! [`frame`] reads B/IP, B/IPv6, BACnet/SC and MS/TP frame headers;
//! [`decode_npdu_layer`] reads their common network and application headers.
//! Malformed octets produce diagnostic data rather than sending any traffic.
//! [`tree`] decodes detailed fields and their source ranges.

// Every front end hands this module octets someone else chose: a capture,
// a pasted hex dump, a frame off the wire. Nothing they hold may make it
// panic (#2916): no unchecked index or slice, no unwrap, expect, panic! or
// unreachable!, and no arithmetic that can overflow. A site that can't
// panic says why in an allow. Tests may do all of these.
#![deny(
    clippy::indexing_slicing,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::unreachable,
    clippy::arithmetic_side_effects
)]
#![cfg_attr(
    test,
    allow(
        clippy::indexing_slicing,
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::unreachable,
        clippy::arithmetic_side_effects
    )
)]

pub mod frame;
mod layers;
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
#[allow(
    clippy::unwrap_used,
    clippy::arithmetic_side_effects,
    reason = "test builders: they encode fixed frames of their own and read no input"
)]
pub mod testing;
pub mod tree;

pub use layers::{DecodedApdu, DecodedNpdu, decode_npdu_layer};
