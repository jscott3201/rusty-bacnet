#![doc = include_str!("../README.md")]
#![cfg_attr(docsrs, feature(doc_cfg))]
#![forbid(unsafe_code)]

pub mod bip;
pub mod identity;
pub mod mstp;
pub mod sc;
pub mod session;
mod source_audit;
// The server's rows for test objects. The session's tests state no value
// types, so `typed` goes unused here.
#[cfg(test)]
#[allow(dead_code)]
#[path = "../../bacnet-server/src/test_rows.rs"]
mod test_rows;
#[cfg(test)]
mod wrapped_session_tests;

/// The link specs a [`NodeBuilder`] is generic over, and what an opened
/// link gives ([`Node::link`]): `bacnet_transport::link`, re-exported so a
/// caller need not name that crate.
pub use bacnet_transport::link;
pub use identity::{DeviceIdentity, NetworkPortEntry, build_database_with_extra};
pub use session::{
    EndpointSession, Node, NodeBuilder, NodeCounters, PolicyCountersSnapshot, RequestSettings,
    SessionConfig, SessionExit, SessionRole, StartError, read_only_server,
};
