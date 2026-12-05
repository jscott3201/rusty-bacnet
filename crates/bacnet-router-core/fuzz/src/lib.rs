//! What the router core's fuzz targets check, one module per target, and
//! the script layout the engine target reads.
//!
//! - [`message`]: `router_message_decode`, every network-message payload
//!   view on the same octets.
//! - [`engine`]: `router_engine`, a router driven by a script of frames and
//!   calls, its sends and state checked after every step.
//! - [`script`]: how a `router_engine` input reads as a script, and how the
//!   seeds write one.
//!
//! The seed inputs in `seeds/<target>/` were harvested from the crate's
//! tests or are built by the `seeds` module; `cargo test`, which `fuzz.sh
//! check` runs, replays every one through its target's check.

pub mod engine;
pub mod message;
pub mod script;

#[cfg(test)]
mod seeds;
