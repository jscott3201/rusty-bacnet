//! This crate's integration tests, in one binary: apart, each file would
//! compile and link the whole stack again (docs/ci.md, "Test binaries").
//!
//! Add a new `tests/<name>.rs` below, or it never runs;
//! `scripts/ci/check-test-modules.py` fails when one is missing.
// Several files include the same support module, each its own copy.
#![allow(clippy::duplicate_mod)]

#[path = "bip_network_numbers.rs"]
mod bip_network_numbers;
#[path = "bip_sc.rs"]
mod bip_sc;
#[path = "device_identity_raw.rs"]
mod device_identity_raw;
#[path = "direct_replies.rs"]
mod direct_replies;
#[path = "full_client.rs"]
mod full_client;
#[path = "full_server.rs"]
mod full_server;
#[path = "mstp_network_numbers.rs"]
mod mstp_network_numbers;
#[path = "node_basic.rs"]
mod node_basic;
#[path = "node_leases.rs"]
mod node_leases;
#[path = "node_lifecycle.rs"]
mod node_lifecycle;
#[path = "node_links.rs"]
mod node_links;
#[path = "node_mstp.rs"]
mod node_mstp;
#[path = "rb16_bip_flows.rs"]
mod rb16_bip_flows;
#[path = "rb16_bip_proof.rs"]
mod rb16_bip_proof;
#[path = "rb16_identity.rs"]
mod rb16_identity;
#[path = "rb16_sc_proof.rs"]
mod rb16_sc_proof;
#[path = "rb17_mstp_extended.rs"]
mod rb17_mstp_extended;
#[path = "rb17_mstp_flows.rs"]
mod rb17_mstp_flows;
#[path = "rb17_mstp_proof.rs"]
mod rb17_mstp_proof;
#[path = "rb18_public_api.rs"]
mod rb18_public_api;
#[path = "read_property_correlation.rs"]
mod read_property_correlation;
#[path = "routed_reads_and_tables.rs"]
mod routed_reads_and_tables;
#[path = "sc_client_network_numbers.rs"]
mod sc_client_network_numbers;
#[path = "sc_link.rs"]
mod sc_link;
#[path = "sc_network_numbers.rs"]
mod sc_network_numbers;
#[path = "source_recipient_public.rs"]
mod source_recipient_public;
