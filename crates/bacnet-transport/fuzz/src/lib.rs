//! What the transport's fuzz targets check, one module per target, and the
//! admission checks the BACnet/SC target runs on each message it decodes.
//!
//! - [`sc`]: `sc_bvlc_decode`, a BACnet/SC BVLC message, its payloads and a
//!   node connection's handling of it.
//! - [`admission`]: the receive-admission checks `sc` runs, against a table
//!   of each function's shape.
//! - [`ethernet`]: `ethernet_llc_decode`, a BACnet frame on ISO 8802-3 with
//!   its LLC header.
//!
//! The seed inputs in `seeds/<target>/` were harvested from the crate's
//! tests or are built by the `seeds` module; `cargo test`, which `fuzz.sh
//! check` runs, replays every one through its target's check.

pub mod admission;
pub mod ethernet;
pub mod sc;

#[cfg(test)]
mod seeds;
