---
section: Migration notes
---
- **Links (Rust API, #2929):** `retain_network_port_lease_internal` of
  `TransportPort` and `NetworkLayer` is `retain_network_port_lease`; a
  transport that forwards it renames it. `AuditReporterStatus`'s changing
  methods are methods of `bacnet_objects::host::AuditStatusUpdates`; import
  it. `network_number::DelayedAnswer` is crate-private.
