//! Hooks for other crates' tests (feature `test-support`), as
//! `bacnet_transport::test_transport` is for the shared test transport. Not
//! for production builds, and outside this crate's semver promise.

pub use crate::network_number::control_writers_requested;
