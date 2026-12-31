#![doc = include_str!("../README.md")]
// Tests always build with std, so feature-off test runs need no imports of
// their own.
#![cfg_attr(all(not(feature = "std"), not(test)), no_std)]
// Denied, not forbidden: `sys`, built only for Windows with `std`, holds the
// crate's one unsafe call and the only allow (#3078). The test
// `unsafe_stays_in_sys` fails on unsafe code or an allow anywhere else.
#![deny(unsafe_code)]

// `format!` and `vec!` without std's prelude. Without `alloc` the crate
// links no allocator at all (#1614).
#[cfg(feature = "alloc")]
#[macro_use]
extern crate alloc;

pub mod bip6_vmac;
// Its shared views are `Arc`s, which need atomic compare-and-swap (#1615).
#[cfg(all(feature = "alloc", target_has_atomic = "ptr"))]
pub mod bip_port;
pub mod bitstring;
// Matches the constructed calendar types, which need alloc.
#[cfg(feature = "alloc")]
pub mod calendar;
#[cfg(feature = "alloc")]
pub mod constructed;
pub mod data_link;
pub mod datatype;
// Replacing a file whole through a synchronized temporary file (#2921).
#[cfg(feature = "std")]
pub mod durable;
pub mod enums;
pub mod error;
// Octets as hex text and back, and a MAC in its link's form (#2926).
pub mod hex;
// What the workspace's own crates share, outside semver (#2929).
pub mod host;
pub mod mac_text;
pub mod map_hash;
pub mod network_number;
// Owned strings and a list, like `constructed`.
#[cfg(feature = "alloc")]
pub mod points;
pub mod primitives;
pub mod protocol_revision;
#[cfg(feature = "qudt")]
pub mod qudt;
pub mod request_settings;
// Owned strings for the hub URIs, like `constructed`.
#[cfg(feature = "alloc")]
pub mod sc_port;
// std's locks, taken whether poisoned or not (#2559).
#[cfg(feature = "std")]
pub mod sync;
// The written-through rename `durable` puts a file in place with (#3078).
#[cfg(all(windows, feature = "std"))]
mod sys;
pub mod text;

// Unsafe code stays in `sys` (#3078).
#[cfg(test)]
mod fence_tests;

/// BACnet MAC address — stack-allocated for typical sizes (≤6 bytes).
///
/// The data links this stack serves use 1-octet (MS/TP), 3-octet (the
/// B/IPv6 VMAC) and 6-octet (B/IP, Ethernet, the B/SC VMAC) MACs, so SmallVec
/// keeps every one of them inline. Only with `alloc`.
#[cfg(feature = "alloc")]
pub type MacAddr = smallvec::SmallVec<[u8; 6]>;

/// The BACnet protocol version this stack implements: the Device object's
/// Protocol_Version (Clause 12.11.12).
///
/// The Device object and the PICS generator both take it from here, so they
/// can't disagree (#2125).
pub const PROTOCOL_VERSION: u16 = 1;
