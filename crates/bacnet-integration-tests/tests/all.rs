//! This crate's integration tests, in one binary: apart, each file would
//! compile and link the whole stack again (docs/ci.md, "Test binaries").
//!
//! Add a new `tests/<name>.rs` below, or it never runs;
//! `scripts/ci/check-test-modules.py` fails when one is missing.
// Several files include the same support module, each its own copy.
#![allow(clippy::duplicate_mod)]

#[path = "audit_query.rs"]
mod audit_query;
#[path = "audit_reporter.rs"]
mod audit_reporter;
#[path = "bip6_network_port.rs"]
mod bip6_network_port;
#[path = "bip6_vmac.rs"]
mod bip6_vmac;
#[path = "bip_forwarded_answer.rs"]
mod bip_forwarded_answer;
#[path = "bip_forwarded_origin.rs"]
mod bip_forwarded_origin;
#[path = "bip_network_numbers.rs"]
mod bip_network_numbers;
#[path = "bip_router_guide.rs"]
mod bip_router_guide;
#[path = "bip_router_source.rs"]
mod bip_router_source;
#[path = "client.rs"]
mod client;
#[path = "client_bip_foreign.rs"]
mod client_bip_foreign;
#[path = "client_bip_network_numbers.rs"]
mod client_bip_network_numbers;
#[path = "client_bip_who_is_datagrams.rs"]
mod client_bip_who_is_datagrams;
#[path = "client_ipv6_network_numbers.rs"]
mod client_ipv6_network_numbers;
#[path = "client_network_numbers.rs"]
mod client_network_numbers;
#[path = "client_routed_router.rs"]
mod client_routed_router;
#[path = "device_identity_bip.rs"]
mod device_identity_bip;
#[path = "endpoint_full_client.rs"]
mod endpoint_full_client;
#[path = "ethernet_network_numbers.rs"]
mod ethernet_network_numbers;
#[path = "first_read.rs"]
mod first_read;
#[path = "first_read_source.rs"]
mod first_read_source;
#[path = "frame_tap.rs"]
mod frame_tap;
#[path = "interop_exchange.rs"]
mod interop_exchange;
#[path = "ipv6_network_numbers.rs"]
mod ipv6_network_numbers;
#[path = "local_apdu_capacity.rs"]
mod local_apdu_capacity;
#[path = "network_number_answers.rs"]
mod network_number_answers;
#[path = "pics_source.rs"]
mod pics_source;
#[path = "router_application.rs"]
mod router_application;
#[path = "router_application_node.rs"]
mod router_application_node;
#[path = "router_application_node_attached.rs"]
mod router_application_node_attached;
#[path = "router_application_node_paths.rs"]
mod router_application_node_paths;
#[path = "router_application_node_roles.rs"]
mod router_application_node_roles;
#[path = "router_application_port_down.rs"]
mod router_application_port_down;
#[path = "router_discovery.rs"]
mod router_discovery;
#[path = "router_forwarder.rs"]
mod router_forwarder;
#[path = "router_forwarder_chain.rs"]
mod router_forwarder_chain;
#[path = "router_forwarder_ports.rs"]
mod router_forwarder_ports;
#[path = "router_forwarder_recipients.rs"]
mod router_forwarder_recipients;
#[path = "sc_lab_pki_source.rs"]
mod sc_lab_pki_source;
#[path = "sc_operator_policy.rs"]
mod sc_operator_policy;
#[path = "sc_operator_policy_source.rs"]
mod sc_operator_policy_source;
#[path = "sc_port_certificates.rs"]
mod sc_port_certificates;
#[path = "server.rs"]
mod server;
#[path = "server_device.rs"]
mod server_device;
#[path = "server_device_source.rs"]
mod server_device_source;
#[path = "server_object_cap.rs"]
mod server_object_cap;
#[path = "shared_endpoint.rs"]
mod shared_endpoint;
#[path = "shared_endpoint_source.rs"]
mod shared_endpoint_source;
// The file includes the generator module it is named after.
#[allow(clippy::module_inception)]
#[path = "support_tables.rs"]
mod support_tables;
