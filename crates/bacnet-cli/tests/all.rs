//! This crate's integration tests, in one binary: apart, each file would
//! compile and link the whole stack again (docs/ci.md, "Test binaries").
//!
//! Add a new `tests/<name>.rs` below, or it never runs;
//! `scripts/ci/check-test-modules.py` fails when one is missing.
// Several files include the same support module, each its own copy.
#![allow(clippy::duplicate_mod)]

#[path = "cli_alarms.rs"]
mod cli_alarms;
#[path = "cli_allow_write.rs"]
mod cli_allow_write;
#[path = "cli_bbmd_nak.rs"]
mod cli_bbmd_nak;
#[path = "cli_capture.rs"]
mod cli_capture;
#[path = "cli_device_text.rs"]
mod cli_device_text;
#[path = "cli_discovery.rs"]
mod cli_discovery;
#[path = "cli_export.rs"]
mod cli_export;
#[path = "cli_find.rs"]
mod cli_find;
#[path = "cli_foreign_bbmd.rs"]
mod cli_foreign_bbmd;
#[path = "cli_format.rs"]
mod cli_format;
#[path = "cli_inventory.rs"]
mod cli_inventory;
#[path = "cli_mstp.rs"]
mod cli_mstp;
#[path = "cli_password_inputs.rs"]
mod cli_password_inputs;
#[path = "cli_read_range.rs"]
mod cli_read_range;
#[path = "cli_read_range_device.rs"]
mod cli_read_range_device;
#[path = "cli_read_states.rs"]
mod cli_read_states;
#[path = "cli_routed.rs"]
mod cli_routed;
#[path = "cli_routed_path_limits.rs"]
mod cli_routed_path_limits;
#[path = "cli_streams.rs"]
mod cli_streams;
#[path = "cli_tags.rs"]
mod cli_tags;
#[path = "cli_values.rs"]
mod cli_values;
#[path = "cli_write_by_name.rs"]
mod cli_write_by_name;
#[path = "cli_write_mcp.rs"]
mod cli_write_mcp;
#[path = "cli_write_tiers.rs"]
mod cli_write_tiers;
#[path = "mcp_connect.rs"]
mod mcp_connect;
#[path = "mcp_stdio.rs"]
mod mcp_stdio;
#[path = "plain_bacnet_pty.rs"]
mod plain_bacnet_pty;
#[path = "sc_authentication.rs"]
mod sc_authentication;
#[path = "sc_ca.rs"]
mod sc_ca;
#[path = "sc_check.rs"]
mod sc_check;
#[path = "sc_check_boundaries.rs"]
mod sc_check_boundaries;
#[path = "sc_check_connect.rs"]
mod sc_check_connect;
#[path = "sc_check_reports.rs"]
mod sc_check_reports;
#[path = "sc_codes.rs"]
mod sc_codes;
#[path = "sc_handshake.rs"]
mod sc_handshake;
#[path = "sc_hub_name_check.rs"]
mod sc_hub_name_check;
#[path = "sc_hub_names.rs"]
mod sc_hub_names;
#[path = "sc_key_exchange.rs"]
mod sc_key_exchange;
#[path = "sc_peer_chain_limit.rs"]
mod sc_peer_chain_limit;
#[path = "tui_guard.rs"]
mod tui_guard;
