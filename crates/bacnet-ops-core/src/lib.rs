//! The I/O-free part of `bacnet-ops`, the high-level BACnet client: what it
//! decodes, shows and reads as text, with no client, no socket, no clock
//! and no async runtime underneath, so it also builds for WebAssembly
//! (`wasm32-unknown-unknown`; #2995).
//!
//! - [`decode`]: one frame of B/IP, B/IPv6, BACnet/SC or MS/TP as a
//!   summary, its layers, or the tree of its fields with their octet
//!   ranges; malformed octets give diagnostics, never a panic;
//! - [`format`](mod@format) and [`label`]: property values as typed data
//!   and display text, device text made safe for a screen or for JSON
//!   ([`format::json`]), and how objects and properties are named;
//! - [`parse`]: the object, property and value grammar (`ai:1`,
//!   `present-value[3]`, `72.5@8`);
//! - [`quoted`]: a character string in double quotes, escaped as the
//!   formatter shows it and the value grammar reads it back;
//! - [`write`](mod@write): a command [`Priority`](write::Priority), and
//!   what a write at one does to a commandable property;
//! - [`octets`]: octets as hex text;
//! - [`target`]: a routed station as a target;
//! - [`error`](mod@error): [`ParseError`](error::ParseError) and
//!   [`PagingFault`](error::PagingFault).
//!
//! `bacnet-ops` re-exports every module here at the path it had there
//! (`bacnet_ops::decode`, `bacnet_ops::format`, ...), so an application on
//! the client needs no dependency on this crate. Depend on it directly
//! where the client can't build or isn't wanted: a browser, an edge worker,
//! a capture viewer.
//!
//! The crate needs `std` (it has no feature to turn it off) and an
//! allocator. Nothing in it reads a clock, a file or the environment. The
//! two readers that page through a device's answers
//! ([`format::alarms::read_event_information`] and
//! [`format::LogColumns::read_state_texts`]) are `async fn`s over a
//! closure the caller gives, and run on any executor.
//!
//! ```
//! use bacnet_ops_core::decode::frame::{Framing, summarize_frame};
//!
//! // A B/IP Original-Broadcast-NPDU carrying a global Who-Is.
//! let frame = [0x81, 0x0B, 0x00, 0x0C, 0x01, 0x20, 0xFF, 0xFF, 0x00, 0xFF, 0x10, 0x08];
//! let summary = summarize_frame(Framing::Bip, &frame);
//! assert_eq!(summary.link_message, "original-broadcast-npdu");
//! assert_eq!(summary.service.as_deref(), Some("who-is"));
//! assert!(summary.broadcast && summary.parse_error.is_none());
//! ```

#![cfg_attr(docsrs, feature(doc_cfg))]
#![forbid(unsafe_code)]

pub mod decode;
pub mod error;
pub mod format;
pub mod label;
pub mod octets;
pub mod parse;
pub mod quoted;
pub mod target;
pub mod write;
