---
section: Migration notes
---
- **Host module paths (Rust API, #2929):** `EndpointReinitializeAudit` is
  `bacnet_server::host::ReinitializeAudit`; `IngressReceivers`' link fields
  are read through `bacnet_endpoint_core::host::NodeReceivers::link()`;
  `network_number::control_writers_requested` is
  `bacnet_server::test_support::control_writers_requested` and
  `OutboundTransactionCoordinator::held_count` needs endpoint-core's
  `test-support` feature.
