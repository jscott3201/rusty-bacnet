---
section: Migration notes
---
- **Host module paths (Rust API, #2929):** `EndpointReinitializeAudit` is
  `bacnet_server::host::ReinitializeAudit`; `IngressReceivers`' link fields
  are read through `bacnet_endpoint_core::host::NodeReceivers::link()`;
  `network_number::control_writers_requested` is in
  `bacnet_server::test_support` (feature `test-support`). A literal of
  `RequestAdmissionCounters` sets `confirmed_peak_active` or ends with
  `..Default::default()`.
