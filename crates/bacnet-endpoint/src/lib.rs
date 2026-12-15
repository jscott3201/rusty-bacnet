#![doc = include_str!("../README.md")]
#![cfg_attr(docsrs, feature(doc_cfg))]
#![forbid(unsafe_code)]

pub mod identity;
pub mod node;
mod source_audit;
// The server's rows for test objects. The node's tests state no value
// types, so `typed` goes unused here.
#[cfg(test)]
#[allow(dead_code)]
#[path = "../../bacnet-server/src/test_rows.rs"]
mod test_rows;

#[cfg(test)]
mod bip_link_tests;
#[cfg(test)]
mod sc_identity_tests;
#[cfg(test)]
mod wrapped_node_tests;

/// The link specs a [`NodeBuilder`] is generic over, and what an opened
/// link gives ([`Node::link`]): `bacnet_transport::link`, re-exported so a
/// caller need not name that crate.
pub use bacnet_transport::link;
pub use identity::{DeviceIdentity, NetworkPortEntry, build_database_with_extra};
pub use node::{
    ClassifierCounters, Node, NodeBuilder, NodeCounters, NodeExit, RequestSettings, StartError,
    read_only_allows, read_only_server,
};
